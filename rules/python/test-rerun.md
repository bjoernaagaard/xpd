Rerunning a test until it passes hides why it fails some of the time. Find the cause, or delete the test and write down why.

```diff lang="python"
-@pytest.mark.flaky(reruns=3)
 def test_worker():
     done = threading.Event()
     start(done)
-    assert done.is_set()
+    assert done.wait(timeout=5)
```

## What the rule reports

The rule reports `pytest.mark.flaky` and an import of `flaky` in a test file.

## How to fix it

Run `xpd check --fix --unsafe-fixes` for directly fixable forms, and `xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) for parameterized forms.

A test that is run again until it passes hides the run where the code was wrong, and it teaches
whoever reads the result to run the suite once more instead of fixing the code. Find why the
test fails some of the time, which is often an order or a wait that the test doesn't control.
When the cause can't be found, delete the test and write down why.
