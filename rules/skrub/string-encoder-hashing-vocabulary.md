`StringEncoder(vectorizer="hashing")` uses scikit-learn's stateless `HashingVectorizer`, so passing a non-`None` `vocabulary` raises `ValueError` during `fit`.

```diff lang="python"
-enc = StringEncoder(vectorizer="hashing", vocabulary=["abc", "def"])
+enc = StringEncoder(vectorizer="tfidf", vocabulary=["abc", "def"])
```

## What the rule reports

Calls to `StringEncoder` that set `vectorizer="hashing"` together with a non-`None` `vocabulary` argument.

## How to fix it

Use `vectorizer="tfidf"` (the default) when supplying a fixed vocabulary, or omit `vocabulary` when using `vectorizer="hashing"`.
