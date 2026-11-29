"""Positive and negative samples for effector pack rules."""

import effector
from effector import ALE, FeatureEffect, RHALE, ShapDP
from effector.axis_partitioning import Agglomerative, DynamicProgramming, Fixed, Greedy


def effects(X_val, model, xs, tight_mask):
    ale = ALE(X_val, model.predict)
    ale.fit("all", binning_method="dp")  # xpd: ale-non-fixed-binning
    ale.fit("wind", binning_method=DynamicProgramming(max_nof_bins=20))  # xpd: ale-non-fixed-binning
    bad_mask_rule = ale.eval("wind", xs, mask=tight_mask, rule="interconnector < 200")  # xpd: mask-and-rule-conflict
    bad_regions_both = ale.find_regions("wind", features="heterogeneous")  # xpd: find-regions-feature-conflict
    bad_regions_none = ale.find_regions()  # xpd: find-regions-feature-conflict

    rhale = RHALE(X_val, model.predict)
    rhale.fit("all", binning_method="greedy")  # xpd: deprecated-greedy-binning
    rhale.fit("wind", binning_method=Greedy())  # xpd: deprecated-greedy-binning

    bad_types = effector.utils.get_feature_types(X_val)  # xpd: deprecated-get-feature-types
    fe = FeatureEffect(X_val, model.predict)
    bad_fe_plot = fe.plot("wind", centering=False, show_plot=False)  # xpd: feature-effect-uncentered-plot
    bad_shap_dp = ShapDP(X_val, model.predict, backend="tree")  # xpd: invalid-shap-backend
    bad_unseeded = effector.ALE(X_val, model.predict, random_state=None)  # xpd: unseeded-random-state

    good_ale = effector.ALE(X_val, model.predict, random_state=0)
    good_ale.fit("all", binning_method="fixed")
    good_ale.fit("wind", binning_method=Fixed(nof_bins=15))
    good_eval = good_ale.eval("wind", xs, rule="interconnector < 200")
    good_regions_one = good_ale.find_regions(feature="wind")
    good_regions_many = good_ale.find_regions(features="heterogeneous")
    rhale.fit("all", binning_method="agglomerative")
    rhale.fit("wind", binning_method=Agglomerative())
    good_types = effector.ingestion.infer_feature_types(X_val)
    good_fe_plot = fe.plot("wind", centering="zero_integral", show_plot=False)
    good_shap_dp = ShapDP(X_val, model.predict, backend="shap")
    return (
        bad_mask_rule,
        bad_regions_both,
        bad_regions_none,
        bad_types,
        bad_fe_plot,
        bad_shap_dp,
        bad_unseeded,
        good_eval,
        good_regions_one,
        good_regions_many,
        good_types,
        good_fe_plot,
        good_shap_dp,
    )
