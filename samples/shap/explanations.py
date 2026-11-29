"""Positive and negative samples for shap pack rules."""

import shap
from shap import KernelExplainer, LinearExplainer, TreeExplainer, bar_plot
from shap.plots import beeswarm, waterfall


def explanations(model, linear_model, X_train, X_val, X_test, ax):
    bg = shap.sample(X_train, 100)

    bad_path_prob = TreeExplainer(model, model_output="probability")  # xpd: tree-explainer-path-dependent-model-output
    bad_path_explicit = shap.TreeExplainer(  # xpd: tree-explainer-path-dependent-model-output
        model, bg, feature_perturbation="tree_path_dependent", model_output="log_loss"
    )
    bad_interv = shap.TreeExplainer(model, feature_perturbation="interventional")  # xpd: tree-explainer-interventional-without-data
    bad_approx = TreeExplainer(model, approximate=True)  # xpd: tree-explainer-deprecated-approximate
    bad_lin_dep = LinearExplainer(linear_model, bg, feature_dependence="independent")  # xpd: linear-explainer-removed-feature-dependence
    bad_lin_pert = shap.LinearExplainer(linear_model, bg, feature_perturbation="interventional")  # xpd: linear-explainer-deprecated-perturbation
    bad_bg_test = shap.TreeExplainer(model, X_test)  # xpd: explainer-background-from-test

    kernel = KernelExplainer(model.predict, bg)
    bad_l1 = kernel.shap_values(X_val, l1_reg="auto")  # xpd: kernel-explainer-l1-reg-auto

    explainer = shap.TreeExplainer(model, bg, feature_perturbation="interventional", model_output="raw")
    sv = explainer(X_val)

    bad_beeswarm_ax = shap.plots.beeswarm(sv, ax=ax, show=False)  # xpd: beeswarm-ax-with-plot-size
    bad_beeswarm_size = beeswarm(sv, ax=ax, plot_size=(8, 4), show=False)  # xpd: beeswarm-ax-with-plot-size
    bad_wf_raw = waterfall(explainer.shap_values(X_val)[0], show=False)  # xpd: plot-raw-shap-values
    bad_bs_raw = shap.plots.beeswarm(explainer.shap_values(X_val), show=False)  # xpd: plot-raw-shap-values
    bad_bar = bar_plot(bad_l1, show=False)  # xpd: legacy-bar-plot

    good_tree = shap.TreeExplainer(model, bg, feature_perturbation="interventional", model_output="probability")
    good_tree_raw = TreeExplainer(model)
    good_sv = good_tree_raw(X_val, approximate=True)
    good_lin = shap.LinearExplainer(linear_model, shap.maskers.Independent(bg))
    good_kernel = kernel.shap_values(X_val, l1_reg="num_features(10)")
    good_wf = shap.plots.waterfall(sv[0], show=False)
    good_bs = shap.plots.beeswarm(sv, ax=ax, plot_size=None, show=False)
    good_bar = shap.plots.bar(sv, show=False)
    return (
        bad_path_prob,
        bad_path_explicit,
        bad_interv,
        bad_approx,
        bad_lin_dep,
        bad_lin_pert,
        bad_bg_test,
        bad_l1,
        bad_beeswarm_ax,
        bad_beeswarm_size,
        bad_wf_raw,
        bad_bs_raw,
        bad_bar,
        good_tree,
        good_sv,
        good_lin,
        good_kernel,
        good_wf,
        good_bs,
        good_bar,
    )
