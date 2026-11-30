"""Positive and negative samples for DSPy pack rules."""

import dspy
from dspy import (
    COPRO,
    GEPA,
    Evaluate,
    InputField,
    JSONAdapter,
    MIPROv2,
    OutputField,
    ReAct,
    ReActV2,
    SignatureOptimizer,
    TwoStepAdapter,
    XMLAdapter,
    configure,
    configure_cache,
    context,
)


class DeprecatedFieldsSignature(dspy.Signature):
    question: str = dspy.InputField(prefix="Q:", desc="Question")  # xpd: deprecated-field-args
    context: str = InputField(format=str, desc="Supporting context")  # xpd: deprecated-field-args
    answer: str = OutputField(parser=str, desc="Short answer")  # xpd: deprecated-field-args


class CleanSignature(dspy.Signature):
    question: str = dspy.InputField(desc="Question")
    answer: str = OutputField(desc="Short answer")


def configure_programs(search_tool, extraction_lm, metric, feedback_metric):
    bad_react_attr = dspy.ReActV2("question -> answer", tools=[search_tool])  # xpd: deprecated-react-v2
    bad_react_direct = ReActV2("question -> answer", tools=[search_tool])  # xpd: deprecated-react-v2
    bad_adapter_attr = dspy.TwoStepAdapter(extraction_lm)  # xpd: deprecated-two-step-adapter
    bad_adapter_direct = TwoStepAdapter(extraction_lm)  # xpd: deprecated-two-step-adapter
    bad_sig_opt = dspy.SignatureOptimizer(metric=metric)  # xpd: deprecated-signature-optimizer
    bad_sig_opt_direct = SignatureOptimizer(metric=metric)  # xpd: deprecated-signature-optimizer
    bad_mipro = dspy.MIPROv2(metric=metric, auto="fast")  # xpd: mipro-v2-invalid-auto
    bad_mipro_direct = MIPROv2(metric=metric, auto="quick")  # xpd: mipro-v2-invalid-auto
    bad_gepa_omitted = dspy.GEPA(metric=feedback_metric, auto="light", track_best_outputs=True)  # xpd: gepa-track-best-outputs-without-stats
    bad_gepa_false = GEPA(metric=feedback_metric, auto="light", track_stats=False, track_best_outputs=True)  # xpd: gepa-track-best-outputs-without-stats

    bad_react_unbounded = dspy.ReAct("question -> answer", tools=[search_tool])  # xpd: unbounded-react-iters
    bad_react_unbounded_direct = ReAct("question -> answer", tools=[search_tool])  # xpd: unbounded-react-iters
    bad_eval_attr = dspy.Evaluate(devset=[], metric=metric)  # xpd: single-threaded-eval
    bad_eval_direct = Evaluate(devset=[], metric=metric)  # xpd: single-threaded-eval

    good_react = dspy.ReAct("question -> answer", tools=[search_tool], max_iters=6)
    good_react_direct = ReAct("question -> answer", tools=[search_tool], max_iters=6)
    good_eval = dspy.Evaluate(devset=[], metric=metric, num_threads=8)
    good_eval_direct = Evaluate(devset=[], metric=metric, num_threads=4)
    good_json_adapter = JSONAdapter()
    good_xml_adapter = XMLAdapter()
    good_copro = COPRO(metric=metric)
    good_mipro_light = dspy.MIPROv2(metric=metric, auto="light")
    good_mipro_none = MIPROv2(metric=metric, auto=None, num_candidates=10)
    good_gepa = GEPA(metric=feedback_metric, auto="light", track_stats=True, track_best_outputs=True)
    good_gepa_default = dspy.GEPA(metric=feedback_metric, auto="medium")
    return (
        bad_react_attr,
        bad_react_direct,
        bad_adapter_attr,
        bad_adapter_direct,
        bad_sig_opt,
        bad_sig_opt_direct,
        bad_mipro,
        bad_mipro_direct,
        bad_gepa_omitted,
        bad_gepa_false,
        bad_react_unbounded,
        bad_react_unbounded_direct,
        bad_eval_attr,
        bad_eval_direct,
        good_react,
        good_react_direct,
        good_eval,
        good_eval_direct,
        good_json_adapter,
        good_xml_adapter,
        good_copro,
        good_mipro_light,
        good_mipro_none,
        good_gepa,
        good_gepa_default,
    )


class UnsafeModule(dspy.Module):
    def __init__(self) -> None:
        super().__init__()
        self.predict = dspy.Predict(CleanSignature)

    def forward(self, question: str) -> dspy.Prediction:
        dspy.configure(adapter=JSONAdapter())  # xpd: configure-in-forward
        configure(adapter=XMLAdapter())  # xpd: configure-in-forward
        dspy.configure_cache(enable_disk_cache=False)  # xpd: cache-disabled-in-module
        configure_cache(enable_memory_cache=False)  # xpd: cache-disabled-in-module
        with dspy.context(cache=False):  # xpd: cache-disabled-in-module
            first = self.predict.forward(question=question)  # xpd: direct-forward-call
        with context(cache=False):  # xpd: cache-disabled-in-module
            return first


class SafeModule(dspy.Module):
    def __init__(self) -> None:
        super().__init__()
        self.predict = dspy.Predict(CleanSignature)

    def forward(self, question: str) -> dspy.Prediction:
        with dspy.context(adapter=JSONAdapter()):
            return self.predict(question=question)


class SubclassedSafeModule(SafeModule):
    def forward(self, question: str) -> dspy.Prediction:
        return super().forward(question=question)
