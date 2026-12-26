//! Least-squares sine fit: `fit_sin @ 0x11e8b4` with an FFT starting guess.
//!
//! ecore links the C translation of MINPACK's `lmder1`, so the solver below follows
//! MINPACK's `lmder`/`qrfac`/`lmpar`/`qrsolv`/`covar` step for step, for four parameters.
//! On noisy nights the search path decides which minimum is found, so another solver
//! would not reproduce Oura's dates. Fused multiply-adds match the arm64 build.
//!
//! This product includes software developed by the University of Chicago, as Operator
//! of Argonne National Laboratory (MINPACK, 1999). Its licence is in `LICENSE-MINPACK`
//! at the root of this crate.

const N: usize = 4;
const TOLERANCE: f64 = 1.490_116_119_384_765_6e-8; // sqrt(f64::EPSILON)
const MAX_EVALUATIONS: usize = 100 * (N + 1);
const STEP_FACTOR: f64 = 100.0;

type Vector = [f64; N];

/// `offset + amplitude * sin(frequency * x + phase)`
#[derive(Clone, Copy, Debug)]
pub struct Sine {
    pub amplitude: f32,
    pub frequency: f32,
    pub phase: f32,
    pub offset: f32,
    pub phase_variance: f32,
}

impl Sine {
    /// `sine_from_range @ 0x11e284`, one point.
    pub fn at(&self, x: f32) -> f32 {
        let angle = x.mul_add(self.frequency, self.phase);
        ((angle as f64).sin() as f32).mul_add(self.amplitude, self.offset)
    }
}

/// Fit `ys` sampled at x = 0, 1, 2, ...
pub fn fit(ys: &[f32]) -> Sine {
    let n = ys.len() as f32;
    let mean = ys.iter().fold(0.0f32, |s, y| s + y) / n;
    let variance = ys.iter().fold(0.0f32, |s, y| s + (y - mean) * (y - mean)) / n;
    let start = [
        (variance.sqrt() * std::f32::consts::SQRT_2) as f64,
        ((1.0 / n) * strongest_bin(ys) as f32) as f64 * std::f64::consts::TAU,
        0.0,
        mean as f64,
    ];
    let data: Vec<f64> = ys.iter().map(|y| *y as f64).collect();
    let mut solver = Solver::new(&data, start);
    solver.minimize();
    let chi = norm(&solver.residuals);
    let variance = chi * chi / (data.len() - N) as f64 * solver.covariance_diagonal(2);
    let [amplitude, frequency, phase, offset] = solver.x.map(|v| v as f32);
    Sine {
        amplitude,
        frequency,
        phase,
        offset,
        phase_variance: variance as f32,
    }
}

/// Non-constant Fourier bin with the largest magnitude, 0 for a flat series.
///
/// ecore uses a single-precision FFT. When bins tie exactly, as for one missing night in
/// an otherwise constant series, its choice comes from rounding and is not reproduced.
fn strongest_bin(ys: &[f32]) -> usize {
    let n = ys.len();
    if ys.iter().all(|y| *y == ys[0]) {
        return 0;
    }
    let (mut best, mut bin) = (0.0f32, 0);
    for k in 1..=n / 2 {
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (i, y) in ys.iter().enumerate() {
            let (s, c) = (std::f64::consts::TAU * ((i * k) % n) as f64 / n as f64).sin_cos();
            re += *y as f64 * c;
            im -= *y as f64 * s;
        }
        let magnitude = (re * re + im * im).sqrt() as f32;
        if magnitude > best {
            (best, bin) = (magnitude, k);
        }
    }
    bin
}

fn norm(v: &[f64]) -> f64 {
    v.iter().fold(0.0f64, |s, x| x.mul_add(*x, s)).sqrt()
}

fn scaled(a: &Vector, b: &Vector) -> Vector {
    std::array::from_fn(|i| a[i] * b[i])
}

struct Solver<'a> {
    data: &'a [f64],
    x: Vector,
    residuals: Vec<f64>,
    /// Jacobian columns; after `factor`, R in the upper triangle.
    r: [Vec<f64>; N],
    pivot: [usize; N],
}

impl<'a> Solver<'a> {
    fn new(data: &'a [f64], x: Vector) -> Self {
        let zero = || vec![0.0; data.len()];
        Solver {
            data,
            x,
            residuals: zero(),
            r: [zero(), zero(), zero(), zero()],
            pivot: [0, 1, 2, 3],
        }
    }

    fn residuals_at(&self, [amplitude, frequency, phase, offset]: Vector) -> Vec<f64> {
        let model = |i: usize| amplitude.mul_add(frequency.mul_add(i as f64, phase).sin(), offset);
        self.data
            .iter()
            .enumerate()
            .map(|(i, y)| y - model(i))
            .collect()
    }

    fn jacobian(&mut self) {
        let [amplitude, frequency, phase, _] = self.x;
        for i in 0..self.data.len() {
            let t = i as f64;
            let angle = frequency.mul_add(t, phase);
            self.r[0][i] = -angle.sin();
            self.r[1][i] = -(amplitude * t) * angle.cos();
            self.r[2][i] = -amplitude * angle.cos();
            self.r[3][i] = -1.0;
        }
    }

    /// MINPACK `qrfac`: Householder QR with column pivoting. Returns the diagonal of R
    /// and the original column norms.
    fn factor(&mut self) -> (Vector, Vector) {
        let columns: Vector = std::array::from_fn(|j| norm(&self.r[j]));
        let (mut diagonal, mut reference) = (columns, columns);
        self.pivot = [0, 1, 2, 3];
        for j in 0..N {
            let mut largest = j;
            for k in j..N {
                if diagonal[k] > diagonal[largest] {
                    largest = k;
                }
            }
            if largest != j {
                self.r.swap(j, largest);
                diagonal[largest] = diagonal[j];
                reference[largest] = reference[j];
                self.pivot.swap(j, largest);
            }
            let (head, tail) = self.r.split_at_mut(j + 1);
            let column = &mut head[j];
            let mut length = norm(&column[j..]);
            if length != 0.0 {
                if column[j] < 0.0 {
                    length = -length;
                }
                column[j..].iter_mut().for_each(|v| *v /= length);
                column[j] += 1.0;
                for (other, k) in tail.iter_mut().zip(j + 1..) {
                    let sum = dot(&column[j..], &other[j..]);
                    add_scaled(&mut other[j..], -(sum / column[j]), &column[j..]);
                    if diagonal[k] != 0.0 {
                        let t = other[j] / diagonal[k];
                        diagonal[k] *= t.mul_add(-t, 1.0).max(0.0).sqrt();
                        let ratio = diagonal[k] / reference[k];
                        if 0.05 * (ratio * ratio) <= f64::EPSILON {
                            diagonal[k] = norm(&other[j + 1..]);
                            reference[k] = diagonal[k];
                        }
                    }
                }
            }
            diagonal[j] = -length;
        }
        (diagonal, columns)
    }

    /// MINPACK `lmder` as called by `lmder1`.
    fn minimize(&mut self) {
        let mut evaluations = 1;
        self.residuals = self.residuals_at(self.x);
        let mut fnorm = norm(&self.residuals);
        let mut lambda = 0.0;
        let (mut scale, mut xnorm, mut radius) = ([0.0; N], 0.0, 0.0);
        let mut first = true;
        loop {
            self.jacobian();
            let (diagonal, columns) = self.factor();
            if first {
                scale = columns.map(|c| if c == 0.0 { 1.0 } else { c });
                xnorm = norm(&scaled(&scale, &self.x));
                radius = if xnorm == 0.0 {
                    STEP_FACTOR
                } else {
                    STEP_FACTOR * xnorm
                };
            }
            let mut work = self.residuals.clone();
            let mut qtf = [0.0; N];
            for j in 0..N {
                if self.r[j][j] != 0.0 {
                    let sum = dot(&self.r[j][j..], &work[j..]);
                    add_scaled(&mut work[j..], -sum / self.r[j][j], &self.r[j][j..]);
                }
                self.r[j][j] = diagonal[j];
                qtf[j] = work[j];
            }
            let mut gradient = 0.0f64;
            if fnorm != 0.0 {
                for j in 0..N {
                    let column = columns[self.pivot[j]];
                    if column != 0.0 {
                        let sum =
                            (0..=j).fold(0.0f64, |s, i| self.r[j][i].mul_add(qtf[i] / fnorm, s));
                        gradient = gradient.max((sum / column).abs());
                    }
                }
            }
            if gradient <= 0.0 {
                return;
            }
            scale = std::array::from_fn(|j| scale[j].max(columns[j]));

            loop {
                let step = self.step(&scale, &qtf, radius, &mut lambda).map(|p| -p);
                let candidate: Vector = std::array::from_fn(|j| self.x[j] + step[j]);
                let pnorm = norm(&scaled(&scale, &step));
                if first {
                    radius = radius.min(pnorm);
                }
                let residuals = self.residuals_at(candidate);
                evaluations += 1;
                let fnorm1 = norm(&residuals);
                let ratio = fnorm1 / fnorm;
                let actual = if 0.1 * fnorm1 < fnorm {
                    ratio.mul_add(-ratio, 1.0)
                } else {
                    -1.0
                };
                let mut linear = [0.0; N];
                for j in 0..N {
                    add_scaled(&mut linear[..=j], step[self.pivot[j]], &self.r[j][..=j]);
                }
                let t1 = norm(&linear) / fnorm;
                let t2 = lambda.sqrt() * pnorm / fnorm;
                let predicted = t1.mul_add(t1, t2 * t2 / 0.5);
                let slope = -t1.mul_add(t1, t2 * t2);
                let gain = if predicted == 0.0 {
                    0.0
                } else {
                    actual / predicted
                };
                if gain <= 0.25 {
                    let mut shrink = if actual >= 0.0 {
                        0.5
                    } else {
                        0.5 * slope / 0.5f64.mul_add(actual, slope)
                    };
                    if 0.1 * fnorm1 >= fnorm || shrink < 0.1 {
                        shrink = 0.1;
                    }
                    radius = shrink * radius.min(pnorm / 0.1);
                    lambda /= shrink;
                } else if lambda == 0.0 || gain >= 0.75 {
                    radius = pnorm / 0.5;
                    lambda *= 0.5;
                }
                if gain >= 1e-4 {
                    self.x = candidate;
                    self.residuals = residuals;
                    xnorm = norm(&scaled(&scale, &self.x));
                    fnorm = fnorm1;
                    first = false;
                }
                let small = |tolerance: f64| {
                    actual.abs() <= tolerance && predicted <= tolerance && 0.5 * gain <= 1.0
                };
                if small(TOLERANCE)
                    || radius <= TOLERANCE * xnorm
                    || evaluations >= MAX_EVALUATIONS
                    || small(f64::EPSILON)
                    || radius <= f64::EPSILON * xnorm
                    || gradient <= f64::EPSILON
                {
                    return;
                }
                if gain.is_nan() || gain >= 1e-4 {
                    break;
                }
            }
        }
    }

    /// MINPACK `lmpar`: the Levenberg-Marquardt parameter and step for a trust radius.
    fn step(&self, scale: &Vector, qtf: &Vector, radius: f64, lambda: &mut f64) -> Vector {
        let r = &self.r;
        let rank = (0..N).find(|j| r[*j][*j] == 0.0).unwrap_or(N);
        let mut work: Vector = std::array::from_fn(|j| if j < rank { qtf[j] } else { 0.0 });
        for j in (0..rank).rev() {
            work[j] /= r[j][j];
            for i in 0..j {
                work[i] = r[j][i].mul_add(-work[j], work[i]);
            }
        }
        let mut x = self.unpivot(&work);
        let mut dx = scaled(scale, &x);
        let mut dxnorm = norm(&dx);
        let mut excess = dxnorm - radius;
        if excess <= 0.1 * radius {
            *lambda = 0.0;
            return x;
        }

        let mut lower = 0.0;
        if rank == N {
            let mut w = self.scaled_direction(scale, &dx, dxnorm);
            for j in 0..N {
                let sum = (0..j).fold(0.0f64, |s, i| r[j][i].mul_add(w[i], s));
                w[j] = (w[j] - sum) / r[j][j];
            }
            let length = norm(&w);
            lower = excess / radius / length / length;
        }
        let gradient: Vector = std::array::from_fn(|j| {
            (0..=j).fold(0.0f64, |s, i| r[j][i].mul_add(qtf[i], s)) / scale[self.pivot[j]]
        });
        let gnorm = norm(&gradient);
        let mut upper = gnorm / radius;
        if upper == 0.0 {
            upper = f64::MIN_POSITIVE / radius.min(0.1);
        }
        *lambda = lambda.max(lower).min(upper);
        if *lambda == 0.0 {
            *lambda = gnorm / dxnorm;
        }

        for iteration in 1.. {
            if *lambda == 0.0 {
                *lambda = f64::MIN_POSITIVE.max(0.001 * upper);
            }
            let root = lambda.sqrt();
            let (solution, s, diagonal) = self.damped(&scale.map(|v| root * v), qtf);
            x = solution;
            dx = scaled(scale, &x);
            dxnorm = norm(&dx);
            let before = excess;
            excess = dxnorm - radius;
            if excess.abs() <= 0.1 * radius
                || (lower == 0.0 && excess <= before && before < 0.0)
                || iteration == 10
            {
                break;
            }
            let mut w = self.scaled_direction(scale, &dx, dxnorm);
            for j in 0..N {
                w[j] /= diagonal[j];
                for i in j + 1..N {
                    w[i] = s[j][i].mul_add(-w[j], w[i]);
                }
            }
            let length = norm(&w);
            let correction = excess / radius / length / length;
            if excess > 0.0 {
                lower = lower.max(*lambda);
            }
            if excess < 0.0 {
                upper = upper.min(*lambda);
            }
            *lambda = lower.max(*lambda + correction);
        }
        x
    }

    fn unpivot(&self, v: &Vector) -> Vector {
        let mut out = [0.0; N];
        for j in 0..N {
            out[self.pivot[j]] = v[j];
        }
        out
    }

    fn scaled_direction(&self, scale: &Vector, dx: &Vector, dxnorm: f64) -> Vector {
        std::array::from_fn(|j| scale[self.pivot[j]] * (dx[self.pivot[j]] / dxnorm))
    }

    /// MINPACK `qrsolv`: solve with a diagonal block appended, by Givens rotations.
    /// Returns the solution, the lower triangle of S and its diagonal.
    fn damped(&self, damping: &Vector, qtf: &Vector) -> (Vector, [Vector; N], Vector) {
        let mut s: [Vector; N] = std::array::from_fn(|j| {
            std::array::from_fn(|i| if i >= j { self.r[i][j] } else { 0.0 })
        });
        let mut work = *qtf;
        let mut diagonal = [0.0; N];
        for j in 0..N {
            let extra = damping[self.pivot[j]];
            if extra != 0.0 {
                let mut row = [0.0; N];
                row[j] = extra;
                let mut right = 0.0;
                for k in j..N {
                    if row[k] == 0.0 {
                        continue;
                    }
                    let (sin, cos);
                    if s[k][k].abs() < row[k].abs() {
                        let cotangent = s[k][k] / row[k];
                        sin = 0.5 / (0.25f64 * cotangent).mul_add(cotangent, 0.25).sqrt();
                        cos = sin * cotangent;
                    } else {
                        let tangent = row[k] / s[k][k];
                        cos = 0.5 / (0.25f64 * tangent).mul_add(tangent, 0.25).sqrt();
                        sin = cos * tangent;
                    }
                    s[k][k] = cos.mul_add(s[k][k], sin * row[k]);
                    let rotated = cos.mul_add(work[k], sin * right);
                    right = (-sin).mul_add(work[k], cos * right);
                    work[k] = rotated;
                    for i in k + 1..N {
                        let rotated = cos.mul_add(s[k][i], sin * row[i]);
                        row[i] = (-sin).mul_add(s[k][i], cos * row[i]);
                        s[k][i] = rotated;
                    }
                }
            }
            diagonal[j] = s[j][j];
        }
        let rank = (0..N).find(|j| diagonal[*j] == 0.0).unwrap_or(N);
        work[rank..].fill(0.0);
        for j in (0..rank).rev() {
            let sum = (j + 1..rank).fold(0.0f64, |t, i| s[j][i].mul_add(work[i], t));
            work[j] = (work[j] - sum) / diagonal[j];
        }
        (self.unpivot(&work), s, diagonal)
    }

    /// One diagonal entry of MINPACK `covar`: the inverse of JᵀJ for parameter `index`.
    fn covariance_diagonal(&self, index: usize) -> f64 {
        let r = &self.r;
        let floor = f64::EPSILON * r[0][0].abs();
        let rank = (0..N).find(|j| r[*j][*j].abs() <= floor).unwrap_or(N);
        let row = (0..N).find(|j| self.pivot[*j] == index).unwrap_or(N);
        if row >= rank {
            return 0.0;
        }
        // Row `row` of R⁻¹, by forward substitution.
        let mut inverse = [0.0; N];
        for j in row..rank {
            let sum = (row..j).fold(0.0f64, |s, i| r[j][i].mul_add(inverse[i], s));
            inverse[j] = (if j == row { 1.0 } else { -sum }) / r[j][j];
        }
        inverse.iter().map(|v| v * v).sum()
    }
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).fold(0.0f64, |s, (x, y)| x.mul_add(*y, s))
}

fn add_scaled(a: &mut [f64], k: f64, b: &[f64]) {
    a.iter_mut()
        .zip(b)
        .for_each(|(x, y)| *x = k.mul_add(*y, *x));
}
