"""Positive and negative samples for optuna-integration pack rules."""

import optuna
import optuna_integration
from optuna import integration
from optuna_integration import (
    LightGBMTuner,
    LightGBMTunerCV,
    MLflowCallback,
    OptunaSearchCV,
    PyCmaSampler,
    XGBoostPruningCallback,
)
from sklearn.model_selection import GroupKFold


def integrations(est, dtrain, dval, trial):
    bad_cma = PyCmaSampler(seed=0)  # xpd: deprecated-integration-classes
    bad_mlflow = MLflowCallback()  # xpd: deprecated-integration-classes
    bad_wandb = optuna_integration.WeightsAndBiasesCallback()  # xpd: deprecated-integration-classes

    bad_tuner_noval = LightGBMTuner({"objective": "binary"}, dtrain)  # xpd: lightgbm-tuner-missing-valid-sets
    bad_tuner_none = LightGBMTuner({"objective": "binary"}, dtrain, valid_sets=None)  # xpd: lightgbm-tuner-missing-valid-sets
    bad_tuner_feat = LightGBMTuner({"objective": "binary"}, dtrain, valid_sets=[dval], feature_name=["a", "b"])  # xpd: lightgbm-tuner-deprecated-feature-args
    bad_tuner_cat = LightGBMTunerCV({"objective": "binary"}, dtrain, categorical_feature=["cat"])  # xpd: lightgbm-tuner-deprecated-feature-args
    bad_tuner_reg = LightGBMTunerCV({"objective": "regression", "metric": "rmse"}, dtrain, nfold=5)  # xpd: lightgbm-tuner-cv-regression-stratified

    bad_search_dist = OptunaSearchCV(est, {"alpha": optuna.distributions.UniformDistribution(0.1, 10.0)})  # xpd: optuna-search-cv-deprecated-distributions
    bad_search_iter = OptunaSearchCV(est, {"alpha": optuna.distributions.FloatDistribution(0.1, 10.0)}, max_iter=0)  # xpd: optuna-search-cv-nonpositive-max-iter

    good_pruner = XGBoostPruningCallback(trial, "validation-rmse")
    good_tuner = LightGBMTuner({"objective": "binary"}, dtrain, valid_sets=[dtrain, dval])
    good_tuner_cv = LightGBMTunerCV({"objective": "regression", "metric": "rmse"}, dtrain, nfold=5, stratified=False)
    good_search = OptunaSearchCV(est, {"alpha": optuna.distributions.FloatDistribution(0.1, 10.0, log=True)}, max_iter=200)
    return (
        bad_cma,
        bad_mlflow,
        bad_wandb,
        bad_tuner_noval,
        bad_tuner_none,
        bad_tuner_feat,
        bad_tuner_cat,
        bad_tuner_reg,
        bad_search_dist,
        bad_search_iter,
        good_pruner,
        good_tuner,
        good_tuner_cv,
        good_search,
    )


def grouped_search(est, X, y, groups):
    distributions = {"alpha": optuna.distributions.FloatDistribution(0.1, 10.0)}
    splitter = GroupKFold(3)
    missing = integration.OptunaSearchCV(est, distributions, cv=splitter)
    missing.fit(X, y)  # xpd: optuna-search-cv-missing-groups

    search = OptunaSearchCV(est, distributions, cv=splitter)
    return search.fit(X, y, groups=groups)


def changed_splitter(est, X, y):
    distributions = {"alpha": optuna.distributions.FloatDistribution(0.1, 10.0)}
    search = OptunaSearchCV(est, distributions, cv=GroupKFold(3))
    search.set_params(cv=3)
    search.fit(X, y)
    search.set_params(cv=GroupKFold(3))
    return search.fit(X, y)  # xpd: optuna-search-cv-missing-groups
