In linearmodels, `PanelOLS.from_formula` has no `entity_effects` argument and raises TypeError, because the formula holds the effects. Write `EntityEffects` or `TimeEffects` as a term of the formula.

```diff lang="python"
-model = PanelOLS.from_formula("lwage ~ 1 + exper", data, entity_effects=True)
+model = PanelOLS.from_formula("lwage ~ 1 + exper + EntityEffects", data)
```

## What the rule reports

The rule reports `entity_effects=` or `time_effects=` given to `PanelOLS.from_formula`. The
constructor takes the two keywords, but `from_formula` reads the effects from the formula.

## How to fix it

`xpd check --fix --unsafe-fixes` applies the fixes of this rule. Check the result, because an unsafe fix can change what the code does.

With the unsafe fix, the term `EntityEffects` or `TimeEffects` is added to a plain string formula that does not already include it, in place of `entity_effects=True` or `time_effects=True`. The call raised before the fix. Other forms (a non-string or interpolated formula, a keyword value other than `True`, a formula that already includes the term, or a call with both keywords) emit a `replace-node` fix plan via `xpd check --plan`.

7.1 and 7.0 raised `TypeError: PanelOLS.from_formula() got an unexpected keyword argument 'entity_effects'`. Three of the 950 public files have the form.
