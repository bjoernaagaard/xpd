"""Positive and negative samples for skore pack rules."""

import skore
from skore import ComparisonReport, EstimatorReport, compare, evaluate


def reports(est, X_train, y_train, X_test, y_test, X, y):
    rep_a = EstimatorReport(est, X_train=X_train, y_train=y_train, X_test=X_test, y_test=y_test)
    rep_b = EstimatorReport(est, X_train=X_train, y_train=y_train, X_test=X_test, y_test=y_test)

    bad_analyze = rep_a.data.analyze()  # xpd: deprecated-data-analyze
    bad_frame = rep_a.metrics.summarize().frame(verbose_name=True, flat_index=True)  # xpd: metrics-frame-verbose-flat-index
    bad_cm = rep_a.metrics.confusion_matrix(data_source="both")  # xpd: confusion-matrix-data-source-both
    bad_cmp_list = ComparisonReport([rep_a])  # xpd: comparison-report-too-few
    bad_cmp_dict = compare({"a": rep_a})  # xpd: comparison-report-too-few
    bad_cmp_empty = skore.compare([])  # xpd: comparison-report-too-few
    bad_eval_str = evaluate(est, X, y, splitter="kfold")  # xpd: evaluate-invalid-string-splitter

    good_summarize = rep_a.data.summarize()
    good_frame = rep_a.metrics.summarize().frame(verbose_name=False, flat_index=True)
    good_cm = rep_a.metrics.confusion_matrix(data_source="test")
    good_cmp = compare([rep_a, rep_b])
    good_cmp_dict = ComparisonReport({"a": rep_a, "b": rep_b})
    good_eval_prefit = evaluate(est, X_test, y_test, splitter="prefit")
    good_eval_cv = skore.evaluate(est, X, y, splitter=5)
    return (
        bad_analyze,
        bad_frame,
        bad_cm,
        bad_cmp_list,
        bad_cmp_dict,
        bad_cmp_empty,
        bad_eval_str,
        good_summarize,
        good_frame,
        good_cm,
        good_cmp,
        good_cmp_dict,
        good_eval_prefit,
        good_eval_cv,
    )
