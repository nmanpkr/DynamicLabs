use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Mode {
    Orthographic,
    Oblique,
    Perspective,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Projection {
    pub initialized: bool,
    pub mode: Mode,
    pub standardize: bool,
    pub strength: f64,
    pub distance: f64,
    pub weights: [[f64; 3]; 6],
}
impl Default for Projection {
    fn default() -> Self {
        Self {
            initialized: false,
            mode: Mode::Orthographic,
            standardize: false,
            strength: 0.6,
            distance: 4.,
            weights: [
                [0.7, 0.3, 0.65],
                [-0.4, 0.8, 0.45],
                [0.3, -0.55, 0.8],
                [0.8, 0.5, -0.3],
                [-0.65, 0.25, 0.7],
                [0.35, 0.85, -0.4],
            ],
        }
    }
}
impl Projection {
    pub fn valid(&self) -> bool {
        self.strength.is_finite()
            && (0. ..=3.).contains(&self.strength)
            && (1. ..=20.).contains(&self.distance)
            && self
                .weights
                .iter()
                .flatten()
                .all(|x| x.is_finite() && x.abs() <= 3.)
    }
    pub fn reduce(&self, mut q: [f64; 9], n: usize) -> [f64; 3] {
        if n > 3 {
            match self.mode {
                Mode::Orthographic => {}
                Mode::Oblique => {
                    for k in 3..n {
                        for axis in 0..3 {
                            q[axis] += self.strength * self.weights[k - 3][axis] * q[k];
                        }
                    }
                }
                Mode::Perspective => {
                    for k in (3..n).rev() {
                        let denominator = self.distance - q[k];
                        if !denominator.is_finite() || denominator <= 0.05 {
                            return [f64::NAN; 3];
                        }
                        let scale = self.distance / denominator;
                        for axis in 0..k {
                            q[axis] *= scale;
                        }
                    }
                }
            }
        }
        [
            q[0],
            if n >= 2 { q[1] } else { 0. },
            if n >= 3 { q[2] } else { 0. },
        ]
    }
    pub fn equation(&self, n: usize) -> String {
        match self.mode {
            Mode::Orthographic => "retain XYZ after the N-D plane rotation".into(),
            Mode::Oblique => format!(
                "XYZ' = XYZ + {} * sum_k(weights[k] * hidden[k]); active weights = {:?}",
                self.strength,
                &self.weights[..n.saturating_sub(3)]
            ),
            Mode::Perspective => format!(
                "for k=D..4: q[1..k-1] *= {} / ({} - q[k]); clip denominator <= 0.05; retain XYZ",
                self.distance, self.distance
            ),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_hidden_coordinate_contributes_to_oblique() {
        let mut p = Projection::default();
        p.mode = Mode::Oblique;
        for k in 3..9 {
            let mut q = [0.; 9];
            q[k] = 2.;
            let xyz = p.reduce(q, k + 1);
            assert!(xyz.iter().any(|x| x.abs() > 0.1));
            for axis in 0..3 {
                assert!((xyz[axis] - 2. * p.strength * p.weights[k - 3][axis]).abs() < 1e-12);
            }
        }
    }
    #[test]
    fn dropping_and_zero_influence_preserve_xyz() {
        let mut p = Projection::default();
        let q = [1., 2., 3., 4., 5., 6., 7., 8., 9.];
        assert_eq!(p.reduce(q, 9), [1., 2., 3.]);
        p.mode = Mode::Oblique;
        p.strength = 0.;
        assert_eq!(p.reduce(q, 9), [1., 2., 3.]);
        assert_eq!(p.reduce(q, 2), [1., 2., 0.]);
    }
    #[test]
    fn four_dimensional_perspective_matches_known_projection() {
        let mut p = Projection::default();
        p.mode = Mode::Perspective;
        p.distance = 4.;
        assert_eq!(
            p.reduce([1., 2., 3., 2., 0., 0., 0., 0., 0.], 4),
            [2., 4., 6.]
        );
        assert!(
            p.reduce([1., 2., 3., 4., 0., 0., 0., 0., 0.], 4)
                .iter()
                .all(|x| x.is_nan())
        );
    }
}
