skfolio AssetPanel distinguishes inactive pairs from missing values for active assets. Its field policy controls what values are valid outside active_mask.

```diff
-FieldCategorical(values=codes, levels=labels, inactive_policy=InactivePolicy.ZERO)
+FieldCategorical(values=codes, levels=labels, inactive_policy=InactivePolicy.MISSING)
```

## What the rule reports

Reserve -1 for missing categorical codes. For numeric fields, use NaN under MISSING, explicitly construct a field with ZERO when zero is meaningful, or use IGNORE when intentionally retaining inactive values. CharacteristicsFactorModel expects the panel as its characteristics input.

## How to fix it

Use `xpd check --fix --unsafe-fixes` to switch `InactivePolicy.ZERO` on `FieldCategorical` to `InactivePolicy.MISSING`, convert `"zero"`, `"missing"`, or `"ignore"` on `Field2D`/`Field3D` to `InactivePolicy` members, and convert `"missing"` or `"ignore"` on `FieldCategorical` to `InactivePolicy` members. Other string `inactive_policy` values (including `"zero"` on `FieldCategorical`) emit a `choose-kwarg-enum` fix plan via `xpd check --plan`. Raw numeric `AssetPanel` fields with `active_mask` and DataFrame `characteristics=` on `CharacteristicsFactorModel.fit`/`partial_fit` emit a `replace-node` fix plan.
