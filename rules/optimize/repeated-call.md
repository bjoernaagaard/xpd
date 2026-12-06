Calling the same pure expression more than once in one function with no intervening write wastes CPU and hides shared data flow. Bind the result once and reuse the local name.

## What the rule reports

Reports repeated pure calls inside the same Python function when no variable read by the call is mutated between occurrences.

## How to fix it

Assign the expression to a descriptive local variable before the first use and reuse that variable.
