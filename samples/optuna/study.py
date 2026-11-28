"""Positive and negative samples for Optuna pack rules."""

import optuna
from optuna.samplers import CmaEsSampler, RandomSampler, TPESampler


def objective(trial):
    bad_u = trial.suggest_uniform("u", 0.0, 1.0)  # xpd: deprecated-suggest-api
    bad_lu = trial.suggest_loguniform("lu", 1e-4, 1.0)  # xpd: deprecated-suggest-api
    bad_du = trial.suggest_discrete_uniform("du", 0.0, 1.0, 0.1)  # xpd: deprecated-suggest-api

    bad_log_zero = trial.suggest_float("lr_zero", 0.0, 1.0, log=True)  # xpd: log-distribution-nonpositive-low
    bad_log_neg = trial.suggest_float("lr_neg", -0.1, 1.0, log=True)  # xpd: log-distribution-nonpositive-low
    bad_int_zero = trial.suggest_int("n_zero", 0, 10, log=True)  # xpd: log-distribution-nonpositive-low

    bad_float_step = trial.suggest_float("f_step", 0.01, 1.0, step=0.01, log=True)  # xpd: log-with-step
    bad_int_step = trial.suggest_int("n_step", 2, 20, step=2, log=True)  # xpd: log-with-step

    good_f = trial.suggest_float("lr", 1e-4, 1e-1, log=True)
    good_f_step = trial.suggest_float("alpha", 0.0, 1.0, step=0.1)
    good_i = trial.suggest_int("depth", 2, 12, log=True)
    good_i_step = trial.suggest_int("leaves", 10, 100, step=10)
    return (
        bad_u
        + bad_lu
        + bad_du
        + bad_log_zero
        + bad_log_neg
        + bad_int_zero
        + bad_float_step
        + bad_int_step
        + good_f
        + good_f_step
        + good_i
        + good_i_step
    )


def studies():
    bad_dir = optuna.create_study(direction="minimize", directions=["minimize", "maximize"])  # xpd: direction-and-directions
    bad_tpe = TPESampler()  # xpd: unseeded-sampler
    bad_rand = RandomSampler()  # xpd: unseeded-sampler
    bad_cma = CmaEsSampler(n_startup_trials=5)  # xpd: unseeded-sampler

    good_tpe = TPESampler(seed=0)
    good_rand = optuna.samplers.RandomSampler(seed=42)
    good_study = optuna.create_study(direction="minimize", sampler=good_tpe)
    good_multi = optuna.create_study(directions=["minimize", "maximize"], sampler=good_rand)
    return bad_dir, bad_tpe, bad_rand, bad_cma, good_study, good_multi
