Dividing a fraction's numerator by its denominator repeats what `float` does. Call `float`.

```diff lang="python"
-price = tick.numerator / tick.denominator
+price = float(tick)
```

## What the rule reports

The rule reports `f.numerator / f.denominator` and `int(f.numerator) / int(f.denominator)`.

## How to fix it

`xpd check --fix --unsafe-fixes` applies the fix of this rule. Check the result, because an unsafe fix can change what the code does.

The unsafe fix writes `float(f)`. For a `fractions.Fraction` both forms give the same correctly rounded float. Other types with `numerator` and `denominator` attributes, such as a SymPy `Rational`, convert through their own `__float__`.
