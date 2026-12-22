//! `btleplug`-backed [`Transport`] for real rings (feature `ble`).

use std::time::{Duration, Instant};

use btleplug::api::{
    Central, CharPropFlags, Characteristic, Manager as _, Peripheral as _, PeripheralProperties,
    ScanFilter, WriteType,
};
use btleplug::platform::{Manager, Peripheral};
use futures::StreamExt;
use tokio::sync::broadcast;

use crate::error::{Error, Result};
use crate::transport::Transport;
use oura_protocol::protocol;

/// Upper bound on the BLE connect + service-discovery + subscribe phase. CoreBluetooth
/// imposes no deadline itself, so without this a ring that won't complete the GATT
/// handshake hangs the caller forever.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Bluetooth SIG company identifier of Oura Health Oy, carried in the ring's
/// manufacturer-specific advertising data.
const OURA_COMPANY_ID: u16 = 0x02B2;

/// Upper bound on the Windows bond step: opening the device, removing a bond
/// without encryption, every pairing attempt, and cancellation cleanup. Pairing
/// can wait on an OS prompt, so this is longer than [`CONNECT_TIMEOUT`].
#[cfg(windows)]
const WINDOWS_BOND_TIMEOUT: Duration = Duration::from_secs(180);

/// Time to wait for GATT service discovery to resolve after connection.
///
/// On Linux/BlueZ, `connect()` completes before GATT service discovery finishes
/// over the air (`Device1.ServicesResolved` remains false for ~0.5–2s).
pub const SERVICES_RESOLVED_TIMEOUT: Duration = Duration::from_millis(2500);

/// Polling interval for retrying service discovery while services resolve.
pub const SERVICES_RESOLVED_POLL_INTERVAL: Duration = Duration::from_millis(150);

/// Resolve the Oura service write characteristic and notification characteristics,
/// retrying service discovery until GATT resolution finishes or `timeout` expires.
///
/// On Linux/BlueZ, `connect()` returns as soon as the ACL link forms, but BlueZ discovers
/// GATT services asynchronously in the background (`ServicesResolved: false`). Calling
/// `discover_services()` immediately often returns an empty characteristic list.
/// This helper retries service discovery for up to `timeout` before reporting
/// `CharacteristicNotFound`.
pub(crate) async fn resolve_oura_characteristics<F, Fut, G, E>(
    mut discover: F,
    mut get_chars: G,
    timeout: Duration,
    poll_interval: Duration,
) -> Result<(Characteristic, Vec<Characteristic>)>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = std::result::Result<(), E>>,
    G: FnMut() -> std::collections::BTreeSet<Characteristic>,
    E: std::fmt::Display,
{
    let deadline = Instant::now() + timeout;
    let mut last_error = None;
    let mut any_discover_ok = false;

    loop {
        match discover().await {
            Ok(()) => {
                any_discover_ok = true;
            }
            Err(e) => {
                tracing::debug!("service discovery attempt returned error: {e}");
                last_error = Some(e.to_string());
            }
        }

        let chars = get_chars();
        if let Some(write_char) = chars.iter().find(|c| c.uuid == protocol::OURA_WRITE).cloned() {
            let notify_chars: Vec<_> = chars
                .into_iter()
                .filter(|c| {
                    c.service_uuid == protocol::OURA_SERVICE
                        && c.properties
                            .intersects(CharPropFlags::NOTIFY | CharPropFlags::INDICATE)
                })
                .collect();
            if !notify_chars.is_empty() {
                return Ok((write_char, notify_chars));
            }
        }

        if Instant::now() >= deadline {
            if let Some(e) = last_error {
                tracing::warn!("service discovery deadline reached, last error: {e}");
                if !any_discover_ok {
                    return Err(Error::Ble(e));
                }
            }
            return Err(Error::CharacteristicNotFound(protocol::OURA_WRITE.to_string()));
        }

        tokio::time::sleep(poll_interval).await;
    }
}

/// A ring discovered while scanning.
#[derive(Clone, Debug)]
pub struct Discovered {
    pub id: String,
    pub name: String,
    pub rssi: i16,
}

/// A connected BLE link to a ring. Notifications from every notify/indicate
/// characteristic in the Oura service are merged into one broadcast stream, which
/// keeps the client working across ring generations that expose extra
/// characteristics (Ring 5 adds `…0004/0005/0006`).
pub struct BleTransport {
    peripheral: Peripheral,
    write_char: Characteristic,
    tx: broadcast::Sender<Vec<u8>>,
    _pump: tokio::task::JoinHandle<()>,
}

async fn first_adapter() -> Result<btleplug::platform::Adapter> {
    let manager = Manager::new().await?;
    manager
        .adapters()
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| Error::Ble("no Bluetooth adapter found".into()))
}

/// The OS scan filter. Rings can list the Oura service as an incomplete 128-bit
/// UUID list, and a WinRT service filter can hide those advertisements, so Windows
/// scans unfiltered and relies on [`is_oura_ring`] instead.
/// Unfiltered on Windows (WinRT drops incomplete 128-bit service UUIDs) and Linux
/// (BlueZ 5.87 can SIGSEGV on `SetDiscoveryFilter` with service UUIDs); macOS keeps
/// the OS service filter.
fn scan_filter() -> ScanFilter {
    if cfg!(any(target_os = "windows", target_os = "linux")) {
        ScanFilter::default()
    } else {
        ScanFilter {
            services: vec![protocol::OURA_SERVICE],
        }
    }
}

/// Whether an advertisement comes from an Oura ring whose name matches `--name`.
///
/// The advertisement must carry the Oura service UUID or Oura's company ID in
/// its manufacturer data. WinRT often drops the service UUID, so the company ID
/// is what identifies the ring there. A name is never enough on its own: on
/// Windows, connecting starts an OS bond before GATT can confirm the device, so
/// an unrelated device named "...oura..." must not be selected.
fn is_oura_ring(props: &PeripheralProperties, name_contains: &str) -> bool {
    let oura = props.services.contains(&protocol::OURA_SERVICE)
        || props.manufacturer_data.contains_key(&OURA_COMPANY_ID);
    oura && name_matches(props.local_name.as_deref().unwrap_or(""), name_contains)
}

/// Whether an advertised local name matches `--name`.
///
/// Scan already requires Oura evidence (see [`is_oura_ring`]), so the name is
/// only a secondary filter. A bonded ring often stops advertising a local name;
/// treating that as a miss (`"".contains("oura") == false`) is
/// https://github.com/Th0rgal/open_oura/issues/13.
/// Empty names therefore pass the default `"Oura"` needle. A more specific needle
/// still requires a name, so `--name "Ring 5"` does not pick every unnamed device.
pub fn name_matches(advertised: &str, needle: &str) -> bool {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    if advertised.is_empty() {
        return needle == "oura";
    }
    advertised.to_lowercase().contains(&needle)
}

/// Scan for Oura rings (see [`is_oura_ring`]), filtered by case-insensitive name
/// substring. Returns candidates sorted by signal strength (strongest first).
pub async fn scan(name_contains: &str, timeout: Duration) -> Result<Vec<Discovered>> {
    let adapter = first_adapter().await?;
    adapter.start_scan(scan_filter()).await?;

    let deadline = Instant::now() + timeout;
    let mut found: Vec<Discovered> = Vec::new();
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(400)).await;
        for p in adapter.peripherals().await? {
            let Some(props) = p.properties().await? else {
                continue;
            };
            if !is_oura_ring(&props, name_contains) {
                continue;
            }
            let name = props.local_name.unwrap_or_default();
            let id = p.id().to_string();
            let entry = Discovered {
                id: id.clone(),
                name: if name.is_empty() {
                    "(unnamed)".into()
                } else {
                    name
                },
                rssi: props.rssi.unwrap_or(i16::MIN),
            };
            match found.iter_mut().find(|d| d.id == id) {
                Some(existing) => *existing = entry,
                None => found.push(entry),
            }
        }
    }
    let _ = adapter.stop_scan().await;
    found.sort_by_key(|d| std::cmp::Reverse(d.rssi));
    Ok(found)
}

impl BleTransport {
    /// Scan for and connect to a ring, selecting the strongest match for
    /// `name_contains`. If `address` is given, only a device whose id matches is
    /// considered.
    pub async fn connect(
        name_contains: &str,
        address: Option<&str>,
        scan_timeout: Duration,
    ) -> Result<Self> {
        let adapter = first_adapter().await?;
        adapter.start_scan(scan_filter()).await?;

        let deadline = Instant::now() + scan_timeout;
        let mut chosen: Option<(Peripheral, i16)> = None;
        while Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(400)).await;
            for p in adapter.peripherals().await? {
                let Some(props) = p.properties().await? else {
                    continue;
                };
                if !is_oura_ring(&props, name_contains) {
                    continue;
                }
                if let Some(addr) = address {
                    if !p.id().to_string().eq_ignore_ascii_case(addr)
                        && !props.address.to_string().eq_ignore_ascii_case(addr)
                    {
                        continue;
                    }
                }
                let rssi = props.rssi.unwrap_or(i16::MIN);
                if chosen.as_ref().map(|(_, r)| rssi > *r).unwrap_or(true) {
                    chosen = Some((p, rssi));
                }
            }
            if chosen.is_some() {
                // brief settle to prefer the strongest advertiser
                tokio::time::sleep(Duration::from_millis(300)).await;
                break;
            }
        }
        let _ = adapter.stop_scan().await;

        let (peripheral, _) = chosen.ok_or(Error::DeviceNotFound)?;

        // A factory-reset ring rejects GATT access until the link is encrypted, and
        // Windows does not bond on its own. Bond first, within a deadline, so a
        // stalled OS ceremony cannot hang the connect.
        #[cfg(windows)]
        tokio::time::timeout(
            WINDOWS_BOND_TIMEOUT,
            crate::windows_bond::ensure_bond(&peripheral.id().to_string()),
        )
        .await
        .map_err(|_| {
            Error::Ble(format!(
                "windows bond: no encrypted bond within {WINDOWS_BOND_TIMEOUT:?}; approve any \
                 Windows pairing prompt and check that no phone is connected to the ring"
            ))
        })??;

        // CoreBluetooth's connect (and, on some stacks, service discovery) has no
        // deadline of its own: a ring that advertises but won't complete the GATT
        // handshake — e.g. because a phone still holds the single peripheral link —
        // makes these calls hang forever. Bound the whole setup phase so we fail with
        // an actionable error instead of blocking indefinitely.
        let write_char = tokio::time::timeout(CONNECT_TIMEOUT, async {
            if !peripheral.is_connected().await? {
                if let Err(first_err) = peripheral.connect().await {
                    tracing::debug!("BLE connect attempt 1 failed ({first_err}); retrying after 1s");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    peripheral.connect().await?;
                }
            }

            let resolve = || {
                resolve_oura_characteristics(
                    || peripheral.discover_services(),
                    || peripheral.characteristics(),
                    SERVICES_RESOLVED_TIMEOUT,
                    SERVICES_RESOLVED_POLL_INTERVAL,
                )
            };
            let mut resolved = resolve().await;
            // On Windows, btleplug caches the empty list from a failed read. Only a
            // disconnect clears that cache.
            if cfg!(windows) && matches!(resolved, Err(Error::CharacteristicNotFound(_))) {
                peripheral.disconnect().await?;
                peripheral.connect().await?;
                resolved = resolve().await;
                if resolved.is_err() {
                    eprintln!(
                        "Cannot read the ring. The Windows pairing can be stale: remove the ring \
                         in Bluetooth settings, then try again."
                    );
                }
            }
            let (write_char, notify_chars) = resolved?;

            for c in &notify_chars {
                peripheral.subscribe(c).await?;
            }
            Ok::<_, Error>(write_char)
        })
        .await
        .map_err(|_| Error::ConnectTimeout)??;

        let (tx, _) = broadcast::channel(256);
        let pump_tx = tx.clone();
        let pump_peripheral = peripheral.clone();
        let pump = tokio::spawn(async move {
            if let Ok(mut stream) = pump_peripheral.notifications().await {
                while let Some(n) = stream.next().await {
                    // Best-effort fan-out; ignore if there are no live receivers.
                    let _ = pump_tx.send(n.value);
                }
            }
        });

        Ok(Self {
            peripheral,
            write_char,
            tx,
            _pump: pump,
        })
    }

    /// Disconnect from the ring.
    pub async fn disconnect(&self) -> Result<()> {
        self.peripheral.disconnect().await?;
        Ok(())
    }
}

#[async_trait::async_trait]
impl Transport for BleTransport {
    async fn write(&self, data: &[u8]) -> Result<()> {
        self.peripheral
            .write(&self.write_char, data, WriteType::WithResponse)
            .await?;
        Ok(())
    }

    fn subscribe(&self) -> broadcast::Receiver<Vec<u8>> {
        self.tx.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::sync::{Arc, Mutex};

    fn advertisement(
        name: Option<&str>,
        service: bool,
        company_id: Option<u16>,
    ) -> PeripheralProperties {
        let mut props = PeripheralProperties {
            local_name: name.map(str::to_owned),
            ..PeripheralProperties::default()
        };
        if service {
            props.services.push(protocol::OURA_SERVICE);
        }
        if let Some(id) = company_id {
            props.manufacturer_data.insert(id, vec![0x04, 0x40]);
        }
        props
    }

    #[test]
    fn service_uuid_or_company_id_identifies_a_ring() {
        let by_service = advertisement(Some("Oura Ring 4"), true, None);
        let by_company = advertisement(None, false, Some(OURA_COMPANY_ID));
        assert!(is_oura_ring(&by_service, "Oura"));
        assert!(is_oura_ring(&by_company, "Oura"));
        assert!(is_oura_ring(&by_company, ""));
    }

    #[test]
    fn name_alone_never_identifies_a_ring() {
        let named = advertisement(Some("Oura Ring Gen3"), false, None);
        let other_company = advertisement(Some("Oura Ring Gen3"), false, Some(0x004C));
        assert!(!is_oura_ring(&named, "Oura"));
        assert!(!is_oura_ring(&other_company, ""));
    }

    #[test]
    fn specific_needle_rejects_an_unnamed_ring() {
        let by_service = advertisement(None, true, None);
        let by_company = advertisement(None, false, Some(OURA_COMPANY_ID));
        assert!(!is_oura_ring(&by_service, "Ring 4"));
        assert!(!is_oura_ring(&by_company, "Ring 5"));
    }

    #[test]
    fn default_needle_accepts_unnamed_bonded_ring() {
        assert!(name_matches("", "Oura"));
        assert!(name_matches("", "oura"));
        assert!(name_matches("Oura Ring 4", "Oura"));
    }

    #[test]
    fn specific_needle_still_requires_a_name() {
        assert!(!name_matches("", "Ring 5"));
        assert!(name_matches("Oura Ring 5", "Ring 5"));
        assert!(!name_matches("Oura Ring 4", "Ring 5"));
    }

    #[test]
    fn empty_needle_matches_everything() {
        assert!(name_matches("", ""));
        assert!(name_matches("anything", "  "));
    }

    fn mock_characteristic(
        uuid: uuid::Uuid,
        service_uuid: uuid::Uuid,
        flags: CharPropFlags,
    ) -> Characteristic {
        Characteristic {
            uuid,
            service_uuid,
            properties: flags,
            descriptors: BTreeSet::new(),
        }
    }

    #[tokio::test]
    async fn resolve_services_not_yet_resolved_retries_and_succeeds() {
        let attempts = Arc::new(Mutex::new(0usize));
        let attempts_disc = attempts.clone();
        let attempts_chars = attempts.clone();

        let (write_char, notify_chars) = resolve_oura_characteristics(
            move || {
                let attempts = attempts_disc.clone();
                async move {
                    let mut lock = attempts.lock().unwrap();
                    *lock += 1;
                    Ok::<(), &str>(())
                }
            },
            move || {
                let lock = attempts_chars.lock().unwrap();
                // Simulate BlueZ: return empty characteristics until attempt 3
                if *lock >= 3 {
                    let mut set = BTreeSet::new();
                    set.insert(mock_characteristic(
                        protocol::OURA_WRITE,
                        protocol::OURA_SERVICE,
                        CharPropFlags::WRITE,
                    ));
                    set.insert(mock_characteristic(
                        uuid::Uuid::from_u128(0x1234_5678),
                        protocol::OURA_SERVICE,
                        CharPropFlags::NOTIFY,
                    ));
                    set
                } else {
                    BTreeSet::new()
                }
            },
            Duration::from_millis(500),
            Duration::from_millis(10),
        )
        .await
        .expect("should succeed once services resolve");

        assert_eq!(write_char.uuid, protocol::OURA_WRITE);
        assert_eq!(notify_chars.len(), 1);
        assert!(*attempts.lock().unwrap() >= 3);
    }

    #[tokio::test]
    async fn resolve_services_times_out_with_characteristic_not_found() {
        let attempts = Arc::new(Mutex::new(0usize));
        let attempts_disc = attempts.clone();

        let err = resolve_oura_characteristics(
            move || {
                let attempts = attempts_disc.clone();
                async move {
                    let mut lock = attempts.lock().unwrap();
                    *lock += 1;
                    Ok::<(), &str>(())
                }
            },
            BTreeSet::new,
            Duration::from_millis(40),
            Duration::from_millis(10),
        )
        .await
        .expect_err("should fail when services never resolve");

        match err {
            Error::CharacteristicNotFound(uuid_str) => {
                assert_eq!(uuid_str, protocol::OURA_WRITE.to_string());
            }
            other => panic!("expected CharacteristicNotFound, got {other:?}"),
        }

        assert!(*attempts.lock().unwrap() > 1);
    }

    #[tokio::test]
    async fn resolve_services_immediate_success() {
        let attempts = Arc::new(Mutex::new(0usize));
        let attempts_disc = attempts.clone();

        let (write_char, _) = resolve_oura_characteristics(
            move || {
                let attempts = attempts_disc.clone();
                async move {
                    let mut lock = attempts.lock().unwrap();
                    *lock += 1;
                    Ok::<(), &str>(())
                }
            },
            || {
                let mut set = BTreeSet::new();
                set.insert(mock_characteristic(
                    protocol::OURA_WRITE,
                    protocol::OURA_SERVICE,
                    CharPropFlags::WRITE,
                ));
                set.insert(mock_characteristic(
                    uuid::Uuid::from_u128(0x1234_5678),
                    protocol::OURA_SERVICE,
                    CharPropFlags::NOTIFY,
                ));
                set
            },
            Duration::from_millis(100),
            Duration::from_millis(10),
        )
        .await
        .expect("immediate resolution should succeed");

        assert_eq!(write_char.uuid, protocol::OURA_WRITE);
        assert_eq!(*attempts.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn resolve_services_recovers_from_transient_discovery_error() {
        let attempts = Arc::new(Mutex::new(0usize));
        let attempts_disc = attempts.clone();
        let attempts_chars = attempts.clone();

        let (write_char, _) = resolve_oura_characteristics(
            move || {
                let attempts = attempts_disc.clone();
                async move {
                    let mut lock = attempts.lock().unwrap();
                    *lock += 1;
                    if *lock == 1 {
                        Err("transient BlueZ D-Bus error")
                    } else {
                        Ok(())
                    }
                }
            },
            move || {
                let lock = attempts_chars.lock().unwrap();
                if *lock >= 2 {
                    let mut set = BTreeSet::new();
                    set.insert(mock_characteristic(
                        protocol::OURA_WRITE,
                        protocol::OURA_SERVICE,
                        CharPropFlags::WRITE,
                    ));
                    set.insert(mock_characteristic(
                        uuid::Uuid::from_u128(0x1234_5678),
                        protocol::OURA_SERVICE,
                        CharPropFlags::NOTIFY,
                    ));
                    set
                } else {
                    BTreeSet::new()
                }
            },
            Duration::from_millis(200),
            Duration::from_millis(10),
        )
        .await
        .expect("should recover from transient error");

        assert_eq!(write_char.uuid, protocol::OURA_WRITE);
    }
}
