"""Positive and negative samples for skrub pack rules."""

import skrub
from skrub import AggJoiner, Joiner, MinHashEncoder, MultiAggJoiner, StringEncoder, choose_float, choose_int, fuzzy_join


def encoders():
    bad_murmur = MinHashEncoder(n_components=30, hashing="murmur", minmax_hash=True)  # xpd: minhash-murmur-with-minmax
    bad_odd = MinHashEncoder(n_components=31, minmax_hash=True)  # xpd: minhash-odd-components-minmax
    bad_vocab = StringEncoder(vectorizer="hashing", vocabulary=["aa", "bb"])  # xpd: string-encoder-hashing-vocabulary

    good_minhash = MinHashEncoder(n_components=32, hashing="fast", minmax_hash=True)
    good_murmur = MinHashEncoder(n_components=31, hashing="murmur", minmax_hash=False)
    good_string = StringEncoder(vectorizer="tfidf", vocabulary=["aa", "bb"])
    good_hashing = StringEncoder(vectorizer="hashing", vocabulary=None)
    return bad_murmur, bad_odd, bad_vocab, good_minhash, good_murmur, good_string, good_hashing


def joiners_and_data_ops(left, right, pred):
    bad_join = Joiner(right, key="k", main_key="k")  # xpd: joiner-conflicting-keys
    bad_agg = AggJoiner(right, operations="mean", key="k", aux_key="k")  # xpd: joiner-conflicting-keys
    bad_multi = MultiAggJoiner([right], [["mean"]], keys=[["k"]], main_keys=[["k"]])  # xpd: joiner-conflicting-keys
    bad_fuzzy = fuzzy_join(left, right, on="k", left_on="k")  # xpd: joiner-conflicting-keys

    bad_cf = choose_float(0.0, 1.0, log=True, name="lr")  # xpd: choose-log-nonpositive-low
    bad_ci = choose_int(low=0, high=10, log=True, name="depth")  # xpd: choose-log-nonpositive-low
    bad_neg = skrub.choose_float(-0.5, 1.0, log=True)  # xpd: choose-log-nonpositive-low

    bad_sub = pred.skb.make_learner(keep_subsampling=True)  # xpd: unfitted-keep-subsampling
    bad_sub_false = pred.skb.make_randomized_search(fitted=False, keep_subsampling=True)  # xpd: unfitted-keep-subsampling

    good_join = Joiner(right, main_key="k_left", aux_key="k_right")
    good_fuzzy = fuzzy_join(left, right, on="k")
    good_cf = choose_float(1e-4, 1.0, log=True, name="lr")
    good_ci = choose_int(0, 10, log=False, name="offset")
    good_sub = pred.skb.make_learner(fitted=True, keep_subsampling=True)
    return (
        bad_join,
        bad_agg,
        bad_multi,
        bad_fuzzy,
        bad_cf,
        bad_ci,
        bad_neg,
        bad_sub,
        bad_sub_false,
        good_join,
        good_fuzzy,
        good_cf,
        good_ci,
        good_sub,
    )
