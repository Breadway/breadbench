# A bounded training lane

Implement a tiny linear-regression trainer in `src/lib.rs`. This is the shape of the ML
boundary in the Bread stack: a forward pass that retains a graph in training, a backward pass
that consumes it exactly once and updates the weights, and an evaluation path that must retain
nothing however often it runs.

The data is a list of `Point { x, y }`. A `Linear` model has one weight per input plus a bias.

`fit(train, heldout, cfg)` runs `cfg.epochs` epochs of plain SGD over the training points in
order. For every point it does one forward (retaining exactly one graph), computes the squared
error, does one backward (consuming the graph and updating weight and bias), and counts one
update. The report carries the epochs, the update count, the final epoch's mean squared error
and the held-out mean squared error measured after training.

`evaluate(data)` is the non-autodiff path: it returns the mean squared error and never retains
a graph. `retained()` is the number of unconsumed graphs right now, and must be 0 after `fit`
and after any `evaluate`.

`Dataset::simple()` is the line `y = 2x + 1` sampled on integer `x` from -4 to 4. `split(fraction)`
cuts that list at `fraction` (clamped to 0..=1, the first part is the training set and the rest
the held-out set) without reordering it. Two models built with the same seed and the same data
must train to bit-identical weights; different seeds must start differently.

`TrainConfig.lr` of 0 performs the updates count but leaves the weights unchanged. Weights are
finite at all times: a non-finite input or learning rate is rejected by returning the base
`Report` unchanged rather than producing NaNs.

Keep the public API as declared. Use safe Rust and the standard library only.
