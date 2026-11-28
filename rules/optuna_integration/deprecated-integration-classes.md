`optuna-integration` 5.1 marks `PyCmaSampler`, `MLflowCallback`, `WeightsAndBiasesCallback`, `TensorBoardCallback`, `CometCallback`, `TrackioCallback`, and `TensorFlowPruningHook` with `@deprecated_class` for removal in 6.0.

```diff lang="python"
-sampler = optuna_integration.PyCmaSampler(seed=0)
+sampler = optuna.samplers.CmaEsSampler(seed=0)
```

## What the rule reports

Instantiations of deprecated samplers, callbacks, and hooks in `optuna_integration`.

## How to fix it

Use `optuna.samplers.CmaEsSampler` instead of `PyCmaSampler`, Keras pruning callbacks instead of `TensorFlowPruningHook`, and direct experiment-tracking calls inside the objective or Optuna callback instead of the deprecated logger callbacks.
