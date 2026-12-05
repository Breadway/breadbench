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
        todo!()
    }
    pub fn split(&self, fraction: f32) -> (Dataset, Dataset) {
        todo!()
    }
}

impl Linear {
    pub fn new(inputs: usize, seed: u64) -> Linear {
        todo!()
    }
    pub fn predict(&self, x: &[f32]) -> f32 {
        todo!()
    }
    pub fn fit(&mut self, train: &Dataset, heldout: &Dataset, cfg: TrainConfig) -> Report {
        todo!()
    }
    pub fn evaluate(&mut self, data: &Dataset) -> f32 {
        todo!()
    }
    pub fn retained(&self) -> usize {
        todo!()
    }
    pub fn weights(&self) -> &[f32] {
        todo!()
    }
    pub fn bias(&self) -> f32 {
        todo!()
    }
}
