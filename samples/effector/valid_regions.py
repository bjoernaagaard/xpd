"""Clean effector find_regions samples covering valid feature, features, and dynamic calls."""

from effector import ALE


def valid_find_regions(X_val, model, region_args, region_kwargs):
    ale = ALE(X_val, model.predict, random_state=0)
    by_positional_name = ale.find_regions("wind")
    by_positional_index = ale.find_regions(0)
    by_feature_kw = ale.find_regions(feature="wind")
    by_feature_with_none = ale.find_regions(feature="wind", features=None)
    by_features_str = ale.find_regions(features="heterogeneous")
    by_features_with_none_kw = ale.find_regions(feature=None, features=["wind", "solar"])
    by_features_with_none_pos = ale.find_regions(None, features="heterogeneous")
    by_varargs = ale.find_regions(*region_args)
    by_kwargs = ale.find_regions(**region_kwargs)
    return (
        by_positional_name,
        by_positional_index,
        by_feature_kw,
        by_feature_with_none,
        by_features_str,
        by_features_with_none_kw,
        by_features_with_none_pos,
        by_varargs,
        by_kwargs,
    )
