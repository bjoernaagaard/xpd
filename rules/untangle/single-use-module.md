Small helper modules imported by a single caller split tightly coupled code across unnecessary files.

## What the rule reports

Reports production modules imported by exactly one non-test module in Python, JS/TS, or Go.

## How to fix it

Inline the module into its sole caller when both change together, or suppress if the file boundary is intentional.
