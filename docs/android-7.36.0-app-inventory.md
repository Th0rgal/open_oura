# Oura Android 7.36.0 app inventory (static)

Static identifiers and schema names extracted from the Oura Android app 7.36.0 (versionCode 261208040), package `com.ouraring.oura`, `base.apk` SHA-256 `55cb7648ef02790ec6c4845f32e3a40f6886152fc63650ee9794793a1d5ad727`. No Oura code is included here; these are class/field/enum facts observed after JADX decompilation. Complements [`android-app-reversing.md`](../android-app-reversing.md), [`ring-features.md`](../ring-features.md), and `tools/oura_protocol.py`.

Artifacts in this directory are generated from the decompiled app and the README tables are derived from them. Treat names as app-internal identifiers, not as proof of runtime behavior.

## Fresh event tags not in upstream `EVENT_TAGS`

The app `RingEventType` enum has 70 entries (0x41–0x8C). These 8 tags are absent from `tools/oura_protocol.py` as of this writing:

| tag | `RingEventType` |
|---|---|
| `0x80` (128) | `API_GREEN_IBI_QUALITY_EVENT` |
| `0x84` (132) | `API_AMBIENT_EVENT` |
| `0x85` (133) | `API_TIME_SYNC_IND_SKIPPED` |
| `0x86` (134) | `API_AOHR_EVENT` |
| `0x87` (135) | `API_ATLAS_METADATA` |
| `0x88` (136) | `API_ATLAS_RAW_BIOZ_DATA` |
| `0x8B` (139) | `API_SPO2_R_PI_EVENT` |
| `0x8C` (140) | `API_VESTA_RAW_DATA` |

Notable name mismatch: `0x59` is `API_VESTA_EVENT` in 7.36.0, while upstream names it `eda_event`. Both `Eda*` and `Vesta*` parser model classes exist; runtime mapping needs verification.

## RingEventType (`com.ouraring.ringeventparser.data.RingEventType`)

| tag (hex) | tag (dec) | enum name |
|---|---|---|
| `0x41` | 65 | `API_RING_START_IND` |
| `0x42` | 66 | `API_TIME_SYNC_IND` |
| `0x43` | 67 | `API_DEBUG_EVENT_IND` |
| `0x44` | 68 | `API_IBI_EVENT` |
| `0x45` | 69 | `API_STATE_CHANGE_IND` |
| `0x46` | 70 | `API_TEMP_EVENT` |
| `0x47` | 71 | `API_MOTION_EVENT` |
| `0x48` | 72 | `API_SLEEP_PERIOD_INFO` |
| `0x49` | 73 | `API_SLEEP_SUMMARY_1` |
| `0x4A` | 74 | `API_PPG_AMPLITUDE_IND` |
| `0x4B` | 75 | `API_SLEEP_PHASE_INFO` |
| `0x4C` | 76 | `API_SLEEP_SUMMARY_2` |
| `0x4D` | 77 | `API_RING_SLEEP_FEATURE_INFO` |
| `0x4E` | 78 | `API_SLEEP_PHASE_DETAILS` |
| `0x4F` | 79 | `API_SLEEP_SUMMARY_3` |
| `0x50` | 80 | `API_ACTIVITY_INFO` |
| `0x51` | 81 | `API_ACTIVITY_SUMMARY_1` |
| `0x52` | 82 | `API_ACTIVITY_SUMMARY_2` |
| `0x53` | 83 | `API_WEAR_EVENT` |
| `0x54` | 84 | `API_RECOVERY_SUMMARY` |
| `0x55` | 85 | `API_SLEEP_HR` |
| `0x56` | 86 | `API_ALERT_EVENT` |
| `0x57` | 87 | `API_RING_SLEEP_FEATURE_INFO_2` |
| `0x58` | 88 | `API_SLEEP_SUMMARY_4` |
| `0x59` | 89 | `API_VESTA_EVENT` |
| `0x5A` | 90 | `API_SLEEP_PHASE_DATA` |
| `0x5B` | 91 | `API_BLE_CONNECTION_IND` |
| `0x5C` | 92 | `API_USER_INFO` |
| `0x5D` | 93 | `API_HRV_EVENT` |
| `0x5E` | 94 | `API_SELFTEST_EVENT` |
| `0x5F` | 95 | `API_RAW_ACM_EVENT` |
| `0x60` | 96 | `API_IBI_AND_AMPLITUDE_EVENT` |
| `0x61` | 97 | `API_DEBUG_DATA` |
| `0x62` | 98 | `API_ON_DEMAND_MEAS` |
| `0x63` | 99 | `API_PPG_PEAK_EVENT` |
| `0x64` | 100 | `API_RAW_PPG_EVENT` |
| `0x65` | 101 | `API_ON_DEMAND_SESSION` |
| `0x66` | 102 | `API_ON_DEMAND_MOTION` |
| `0x67` | 103 | `API_RAW_PPG_SUMMARY` |
| `0x68` | 104 | `API_RAW_PPG_DATA` |
| `0x69` | 105 | `API_TEMP_PERIOD` |
| `0x6A` | 106 | `API_SLEEP_PERIOD_INFO_2` |
| `0x6B` | 107 | `API_MOTION_PERIOD` |
| `0x6C` | 108 | `API_FEATURE_SESSION` |
| `0x6D` | 109 | `API_MEAS_QUALITY_EVENT` |
| `0x6E` | 110 | `API_SPO2_IBI_AND_AMPLITUDE_EVENT` |
| `0x6F` | 111 | `API_SPO2_EVENT` |
| `0x70` | 112 | `API_SPO2_SMOOTHED_EVENT` |
| `0x71` | 113 | `API_GREEN_IBI_AND_AMP_EVENT` |
| `0x72` | 114 | `API_SLEEP_ACM_PERIOD` |
| `0x73` | 115 | `API_EHR_TRACE_EVENT` |
| `0x74` | 116 | `API_EHR_ACM_INTENSITY_EVENT` |
| `0x75` | 117 | `API_SLEEP_TEMP_EVENT` |
| `0x76` | 118 | `API_BEDTIME_PERIOD` |
| `0x77` | 119 | `API_SPO2_DC_EVENT` |
| `0x79` | 121 | `API_SELFTEST_DATA_EVENT` |
| `0x7A` | 122 | `API_TAG_EVENT` |
| `0x7E` | 126 | `API_REAL_STEP_EVENT_FEATURE_ONE` |
| `0x7F` | 127 | `API_REAL_STEP_EVENT_FEATURE_TWO` |
| `0x80` | 128 | `API_GREEN_IBI_QUALITY_EVENT` |
| `0x81` | 129 | `API_CVA_RAW_PPG_DATA` |
| `0x82` | 130 | `API_SCAN_START` |
| `0x83` | 131 | `API_SCAN_END` |
| `0x84` | 132 | `API_AMBIENT_EVENT` |
| `0x85` | 133 | `API_TIME_SYNC_IND_SKIPPED` |
| `0x86` | 134 | `API_AOHR_EVENT` |
| `0x87` | 135 | `API_ATLAS_METADATA` |
| `0x88` | 136 | `API_ATLAS_RAW_BIOZ_DATA` |
| `0x8B` | 139 | `API_SPO2_R_PI_EVENT` |
| `0x8C` | 140 | `API_VESTA_RAW_DATA` |

Source JSON: [`ring_event_types.json`](ring_event_types.json) (70 entries).

## FeatureCapabilityId (`com.ouraring.core.model.FeatureCapabilityId`)

| value | enum name |
|---|---|
| 0 (`0x00`) | `CAP_BACKGROUND_DFU` |
| 1 (`0x01`) | `CAP_RESEARCH_DATA` |
| 2 (`0x02`) | `CAP_DAYTIME_HR` |
| 3 (`0x03`) | `CAP_EXERCISE_HR` |
| 4 (`0x04`) | `CAP_SPO2` |
| 5 (`0x05`) | `CAP_BUNDLING` |
| 6 (`0x06`) | `CAP_ENCRYPTED_API` |
| 7 (`0x07`) | `CAP_TAP_TO_TAG` |
| 8 (`0x08`) | `CAP_RESTING_HR` |
| 9 (`0x09`) | `CAP_APP_AUTH` |
| 10 (`0x0A`) | `CAP_BLE_MODE` |
| 11 (`0x0B`) | `CAP_REAL_STEPS` |
| 12 (`0x0C`) | `CAP_EXPERIMENTAL` |
| 13 (`0x0D`) | `CAP_CVA_PPG_SAMPLER` |
| 14 (`0x0E`) | `CAP_CHARGING_CONTROL` |
| 15 (`0x0F`) | `CAP_GREENLEAF` |
| 16 (`0x10`) | `CAP_AMBIENT_LIGHT` |
| 17 (`0x11`) | `CAP_SPECIAL_FEATURE` |
| 18 (`0x12`) | `CAP_RAW_DATA_SAMPLER` |
| 19 (`0x13`) | `CAP_AOHR` |
| 21 (`0x15`) | `CAP_ATLAS` |
| 22 (`0x16`) | `CAP_LONG_EVENTS` |
| 25 (`0x19`) | `CAP_MW_PPG_SAMPLER` |
| 26 (`0x1A`) | `CAP_EDA` |
| 27 (`0x1B`) | `CAP_ALERT` |
| 29 (`0x1D`) | `CAP_RAW_DATA_EVENTS` |
| 30 (`0x1E`) | `CAP_HR_BROADCASTING` |
| 36 (`0x24`) | `CAP_DUTY_CYCLED_ADV` |
| 39 (`0x27`) | `CAP_BASALT` |

Source JSON: [`feature_capability_ids.json`](feature_capability_ids.json) (29 entries).

## RawEventTypes groups (`com.ouraring.ringeventparser.data.RawEventTypes`)

- **TIME**: `API_TIME_SYNC_IND`, `API_DEBUG_EVENT_IND`, `API_RING_START_IND`
- **AMBIENT**: `API_AMBIENT_EVENT`
- **TIMESERIES_DATA**: `API_DEBUG_DATA`, `API_STATE_CHANGE_IND`, `API_BLE_CONNECTION_IND`, `API_IBI_AND_AMPLITUDE_EVENT`, `API_FEATURE_SESSION`, `API_SELFTEST_DATA_EVENT`, `API_SCAN_START`, `API_SCAN_END`, `API_RING_START_IND`
- **PPG**: `API_FEATURE_SESSION`, `API_CVA_RAW_PPG_DATA`
- **VESTA**: `API_FEATURE_SESSION`, `API_VESTA_RAW_DATA`
- **FEATURE_SESSION**: `API_FEATURE_SESSION`
- **STATELESS_ACTIVITY_EVENTS**: `API_WEAR_EVENT`, `API_ACTIVITY_INFO`, `API_ALERT_EVENT`
- **WHR**: `API_FEATURE_SESSION`, `API_EHR_TRACE_EVENT`, `API_EHR_ACM_INTENSITY_EVENT`
- **GREEN_IBI**: `API_FEATURE_SESSION`, `API_GREEN_IBI_QUALITY_EVENT`

Source JSON: [`raw_event_types.json`](raw_event_types.json).

## Event parser wire messages (`Ringeventparser` protobuf-like classes)

The decompiled `com.ouraring.ringeventparser.Ringeventparser` holds 176 message classes with `*_FIELD_NUMBER` constants and 1194 fields. Example:

`IbiAndAmplitudeEvent`: timestamp=1, ibi=2, amp=3, timestamp_original=4

Full message/field-number map: [`ring_event_parser_messages.json`](ring_event_parser_messages.json).

## Realm/state model field names (`com.ouraring.core.realm.model.dist.android.*Fields`)

227 model field-schema classes, 2552 snake_case keys; e.g. `AADActivityHistoryFeatureSet`: `behavior_id`, `day`, `end_time`, `end_time_tz`, `id`, `job_runner_version`, `meta.updated_at`, `meta.version`, `payload_version`, `producer_timestamp`, `source_collection`, `source_collection_record_id`, `start_time`, `start_time_tz`.

Full map: [`realm_model_fields.json`](realm_model_fields.json).

## Backend feature definitions (`FeatureDefinitions`)

669 authenticated feature-flag classes and 12 unauthenticated classes, with their property names. Source JSON: [`feature_definitions.json`](feature_definitions.json).

## App server models (`AppServerModels`)

586 nested classes; 292 classes carry enum-like literal/index/value constants (e.g. hardware types, product/colour values, server enums). Source JSON: [`app_server_models.json`](app_server_models.json).

## OuraKit operations/enums

73 operation-side classes; request tags observed: `Authenticate`=47, `CheckSleepAnalysis`=40, `DFUActivate`=43, `DFUBlockTransfer`=43, `DFUReset`=43, `DFUStart`=43, `EnableBundling`=47, `EnableFlightMode`=38, `ExtGetEvent`=47, `GetAuthNonce`=47, `GetBatteryLevel`=12, `GetCapabilities`=47, `GetDutyCycledAdvDutyCycle`=47, `GetDutyCycledAdvInfo`=47, `GetEvent`=16, `GetFeatureLatestValues`=47, `GetFeatureParam`=47, `GetFeatureStatus`=47, `GetFirmwareVersion`=8, `GetHrBroadcastingInfo`=47, `GetProductInfo`=24, `RDataClear`=3, `RDataStop`=3, `ResetMemory`=26, `RunSelfTest`=10, `SecurityApiOperation`=47, `SetAuthKey`=36, `SetBleMode`=22, `SetFeatureMode`=47, `SetFeatureParameters`=47, `SetFeatureParametersWithResult`=47, `SetFeatureSubscription`=47, `SetManufacturingInfo`=55, `SetNotification`=28, `SetRealtimeMeasurements`=6, `SetRingChargingStatusSubscription`=47, `SetRingMode`=49, `StartFwUpdate`=14, `SyncManufacturingInfo`=57, `SyncTime`=18.

Source JSON: [`ourakit_operations.json`](ourakit_operations.json). Other enums (capabilities, RingInfo color/design/hardware type, FeatureMode/FeatureRequestResult, RDataRequestSubtag, etc.) are in [`enums.json`](enums.json).

## Caveats

- Source: Oura Android 7.36.0 (261208040), `base.apk`; the APKM also contains `split_ring_firmware.apk` etc., not included here.
- Static decompilation (JADX 1.5.5 through REA 6.7.0 / `jadx-headless-mcp` 0.7.1) had 302 decompile errors; a few generated getters/types may be missing or approximated. Field numbers, enum tags and string names are collected directly from the decompiled constants.
- App-internal names may differ from wire/protobuf names; no runtime behaviour is claimed.
