#[derive(Clone, Debug)]
pub struct Parameter {
    values: Vec<f32>,
    tracked: bool,
}
impl Parameter {
    pub fn tracked(values: Vec<f32>) -> Self {
        Self {
            values,
            tracked: true,
        }
    }
    pub fn untracked(values: Vec<f32>) -> Self {
        Self {
            values,
            tracked: false,
        }
    }
    pub fn requires_grad(&self) -> bool {
        self.tracked
    }
    pub fn values(&self) -> &[f32] {
        &self.values
    }
    pub fn load_values(&mut self, values: Vec<f32>) {
        if values.len() == self.values.len() {
            self.values = values
        }
    }
}
pub struct Output {
    value: f32,
    input: Vec<f32>,
    graph: bool,
    consumed: bool,
    /// The engine that created this graph, so another engine cannot consume
    /// (and decrement) it.
    engine: u64,
}
impl Output {
    pub fn value(&self) -> f32 {
        self.value
    }
}
pub struct Engine {
    graphs: usize,
    id: u64,
}
impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}
impl Engine {
    pub fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            graphs: 0,
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        }
    }
    pub fn retained_graphs(&self) -> usize {
        self.graphs
    }
    pub fn forward_train(&mut self, input: &[f32], p: &Parameter) -> Output {
        let graph = p.tracked;
        if graph {
            self.graphs += 1
        }
        Output {
            value: input.iter().zip(&p.values).map(|(a, b)| a * b).sum(),
            // A frozen forward is the non-autodiff path: it retains nothing.
            input: if graph { input.to_vec() } else { Vec::new() },
            graph,
            consumed: !graph,
            engine: self.id,
        }
    }
    pub fn forward_eval(&self, input: &[f32], p: &Parameter) -> Output {
        Output {
            value: input.iter().zip(&p.values).map(|(a, b)| a * b).sum(),
            input: Vec::new(),
            graph: false,
            consumed: true,
            engine: self.id,
        }
    }
    pub fn backward(&mut self, out: &mut Output, p: &mut Parameter, lr: f32) -> bool {
        if out.engine != self.id
            || !out.graph
            || out.consumed
            || !p.tracked
            || out.input.len() != p.values.len()
        {
            return false;
        }
        for (w, x) in p.values.iter_mut().zip(&out.input) {
            *w -= lr * x;
        }
        out.consumed = true;
        // The graph and its saved input are released, not only uncounted.
        out.graph = false;
        out.input = Vec::new();
        self.graphs = self.graphs.saturating_sub(1);
        true
    }
}
