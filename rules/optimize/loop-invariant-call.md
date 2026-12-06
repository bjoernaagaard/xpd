Evaluating an invariant pure call inside a loop repeats identical work on every iteration.

## What the rule reports

Reports pure calls inside Python loops or comprehensions whose arguments are not modified by the loop.

## How to fix it

Move the call before the loop and reference the local variable inside the loop body.
