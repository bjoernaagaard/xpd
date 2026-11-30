Group-aware splitters need a group label for each row. When `OptunaSearchCV`
uses a group-aware splitter, pass those labels to `fit(X, y, groups=groups)`.
Alternatively, supply explicit folds computed with the groups.
