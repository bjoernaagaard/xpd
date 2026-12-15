Calling the same pure expression more than once in one function with no intervening write wastes CPU and hides shared data flow. Bind the result once and reuse the local name.

## What the rule reports

Reports repeated calls inside the same Python function when no variable read by the call is mutated between occurrences.

The rule leaves alone a call that passes a random generator or calls one of its methods, a call
that changes state, and a call to a function of the same file that changes state. A call
that is not proven pure may read state outside the program, so a call that writes such state
between two occurrences, such as `path.write_text(...)`, `mkdir` or `unlink`, ends the run.

## How to fix it

Assign the expression to a descriptive local variable before the first use and reuse that variable.

`xpd check --fix --unsafe-fixes` binds the value itself when xpd can show that the call has no
effect: a `math` or `cmath` function, a listed NumPy or SciPy function, a built-in such as `len`
or `round`, a read-only method such as `.mean()` or `.item()`, or a function of the same file
whose body only computes a value from what it reads. Any other call keeps a refactor brief, which
`xpd plan` lists.
