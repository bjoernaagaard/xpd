Recomputing the same boolean mask or filtered slice across multiple lines scans the same array or DataFrame repeatedly. Bind the mask once and reuse it.

## What the rule reports

Reports identical boolean masks or masked slices evaluated more than once inside one Python function with no intervening mutation.

## How to fix it

Store the mask in a local variable and reuse it at each site.
