#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Dataset {
    pub points: Vec<Point>,
}

#[derive(Clone, Copy, Debug)]
pub struct TrainConfig {
    pub lr: f32,
    pub epochs: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub epochs: usize,
    pub updates: usize,
    pub train_loss: f32,
    pub heldout_loss: f32,
}

pub struct Linear {
    weights: Vec<f32>,
    bias: f32,
    graphs: usize,
}

impl Dataset {
    pub fn simple() -> Dataset {
        Dataset {
            points: (-4..=4)
                .map(|x| Point {
                    x: x as f32,
                    y: 2.0 * x as f32 + 1.0,
                })
                .collect(),
        }
    }

    pub fn split(&self, fraction: f32) -> (Dataset, Dataset) {
        let f = if fraction.is_nan() {
            0.0
        } else {
            fraction.clamp(0.0, 1.0)
        };
        let cut = ((self.points.len() as f32) * f).round() as usize;
        let cut = cut.min(self.points.len());
        (
            Dataset {
                points: self.points[..cut].to_vec(),
            },
            Dataset {
                points: self.points[cut..].to_vec(),
            },
        )
    }
}

/// xorshift64* - the same small generator the rest of the harness uses.
fn next(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

fn seeded(seed: u64) -> u64 {
    seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1
}

impl Linear {
    pub fn new(inputs: usize, seed: u64) -> Linear {
        let mut s = seeded(seed);
        let weights = (0..inputs)
            .map(|_| (next(&mut s) >> 40) as f32 / (1u64 << 24) as f32 - 0.5)
            .collect();
        Linear {
            weights,
            bias: 0.0,
            graphs: 0,
        }
    }

    pub fn predict(&self, x: &[f32]) -> f32 {
        self.bias + self.weights.iter().zip(x).map(|(w, v)| w * v).sum::<f32>()
    }

    pub fn fit(&mut self, train: &Dataset, heldout: &Dataset, cfg: TrainConfig) -> Report {
        let finite = cfg.lr.is_finite()
            && train
                .points
                .iter()
                .all(|p| p.x.is_finite() && p.y.is_finite())
            && self.weights.iter().all(|w| w.is_finite());
        if !finite {
            return Report {
                epochs: 0,
                updates: 0,
                train_loss: f32::INFINITY,
                heldout_loss: f32::INFINITY,
            };
        }
        let mut updates = 0usize;
        let mut loss = 0.0f32;
        for _ in 0..cfg.epochs {
            let mut epoch_loss = 0.0f32;
            for p in &train.points {
                // Forward: exactly one graph is retained.
                self.graphs += 1;
                let error = self.predict(&[p.x]) - p.y;
                epoch_loss += error * error;
                // Backward: consume it, and one SGD update.
                let grad = 2.0 * error;
                for w in &mut self.weights {
                    *w -= cfg.lr * grad * p.x;
                }
                self.bias -= cfg.lr * grad;
                self.graphs -= 1;
                updates += 1;
            }
            loss = if train.points.is_empty() {
                0.0
            } else {
                epoch_loss / train.points.len() as f32
            };
        }
        let heldout_loss = self.evaluate(heldout);
        Report {
            epochs: cfg.epochs,
            updates,
            train_loss: loss,
            heldout_loss,
        }
    }

    /// The non-autodiff path: it never retains a graph.
    pub fn evaluate(&mut self, data: &Dataset) -> f32 {
        if data.points.is_empty() {
            return 0.0;
        }
        let mut sum = 0.0f32;
        for p in &data.points {
            let error = self.predict(&[p.x]) - p.y;
            sum += error * error;
        }
        sum / data.points.len() as f32
    }

    pub fn retained(&self) -> usize {
        self.graphs
    }

    pub fn weights(&self) -> &[f32] {
        &self.weights
    }

    pub fn bias(&self) -> f32 {
        self.bias
    }
}
