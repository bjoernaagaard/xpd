# Keep sample dependencies and fix boundaries explicit

Status. Accepted.

`samples/pipeline/train.py` and `samples/pipeline/leaky.py` put the source file of `add_features` in the training contract. Joblib stores that callable by module and name, so loading the model needs access to its implementation.

The panel index sample marks a list that already contains the expected-diagnostic directive. This exercises the rule's report without a fix, because rewriting the whole list could drop a comment. The Plotly receiver samples also cover bindings that stop the proof. A decorator can replace a function, `map` supplies its arguments indirectly, and a call through an object's method needs evidence about the receiver class.

Evidence. See `samples/pipeline/train.py`, `samples/pipeline/leaky.py`, `samples/linearmodels/panel.py` and `samples/plotly/engine.py`.
