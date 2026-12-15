Evaluating an invariant pure call inside a loop repeats identical work on every iteration.

## What the rule reports

Reports calls inside Python loops or comprehensions that read nothing the loop changes.

The rule leaves alone a call that passes a random generator or calls one of its methods, the
context manager of a `with` statement, a call that changes state or allocates a fresh object per
iteration (such as `clone`, `copy`, `deepcopy`, `empty`, or a same-file factory function returning
a fresh object or mutable container), a call whose returned object is mutated inside the loop, a
call that reads a name defined or bound in the loop (`def`, `class`, or local alias of a mutated
name), a call reading a value mutated through a callee in the loop, a call to a function of
the same file whose body reads a name that the loop changes, and a call that is not proven pure
in a loop that writes state outside the program, such as a file with `write_text`.

## How to fix it

Move the call before the loop and reference the local variable inside the loop body.

`xpd check --fix --unsafe-fixes` moves the call itself when xpd can show that it has no effect:
a `math` or `cmath` function, a listed NumPy or SciPy function, a built-in such as `len` or
`round`, a read-only method such as `.mean()` or `.item()`, or a function of the same file whose
body only computes a value from what it reads. Any other call keeps a refactor brief, which
`xpd plan` lists.
