# Core workflow categories (Stage 1 and Stage 2 locked)

27 modeling packages across Group 1 (13 scikit-learn ecosystem packages) and Group 2 (14 adjacent modeling packages). All 3,076 concrete public classes are verified at pinned index versions with zero omissions across all 3,168 indexed class entries. Group 3 infrastructure packages (`pandas`, `scipy`, `polars`, `numpy`, `plotly`, `hamilton`, `dspy`) are excluded.

## 1. Splitters (locked)

| Library or module | Splitters |
| --- | --- |
| `mapie.subsample` | `BlockBootstrap`, `Subsample` |
| `skfolio.model_selection` | `CombinatorialPurgedCV`, `MultipleRandomizedCV`, `WalkForward` |
| `sklearn.model_selection` | `GroupKFold`, `GroupShuffleSplit`, `KFold`, `LeaveOneGroupOut`, `LeaveOneOut`, `LeavePGroupsOut`, `LeavePOut`, `PredefinedSplit`, `RepeatedKFold`, `RepeatedStratifiedKFold`, `ShuffleSplit`, `StratifiedGroupKFold`, `StratifiedKFold`, `StratifiedShuffleSplit`, `TimeSeriesSplit` |
| `sklego.model_selection` | `ClusterFoldValidation`, `GroupTimeSeriesSplit`, `TimeGapSplit` |
| `skore` | `TrainTestSplit` |

## 2. Hyperparameter search (optimisers)

| Library or module | Hyperparameter search (optimisers) |
| --- | --- |
| `mlforecast.auto` | `AutoMLForecast` |
| `mlforecast.lgb_cv` | `LightGBMCV` |
| `optuna` | `Study` |
| `optuna.samplers` | `BruteForceSampler`, `CmaEsSampler`, `GPSampler`, `GridSampler`, `NSGAIIISampler`, `NSGAIISampler`, `PartialFixedSampler`, `QMCSampler`, `RandomSampler`, `TPESampler` |
| `optuna_integration` | `BoTorchSampler`, `LightGBMTuner`, `LightGBMTunerCV`, `OptunaSearchCV`, `PyCmaSampler` |
| `skfolio.model_selection` | `OnlineGridSearch`, `OnlineRandomizedSearch` |
| `sklearn.model_selection` | `GridSearchCV`, `HalvingGridSearchCV`, `HalvingRandomSearchCV`, `ParameterGrid`, `ParameterSampler`, `RandomizedSearchCV`, `TunedThresholdClassifierCV` |
| `skrub` | `OptunaParamSearch`, `ParamSearch` |
| `statsmodels.api.gam` | `MultivariateGAMCVPath` |
| `statsmodels.gam.gam_cross_validation.gam_cross_validation` | `MultivariateGAMCV` |

## 3. Scalers and distribution transforms

| Library or module | Scalers and distribution transforms |
| --- | --- |
| `feature_engine.outliers` | `ArbitraryOutlierCapper`, `Winsorizer` |
| `feature_engine.scaling` | `MeanNormalizationScaler` |
| `feature_engine.transformation` | `ArcSinhTransformer`, `ArcsinTransformer`, `BoxCoxTransformer`, `LogCpTransformer`, `LogTransformer`, `PowerTransformer`, `ReciprocalTransformer`, `YeoJohnsonTransformer` |
| `skfolio.preprocessing` | `CSGaussianRankScaler`, `CSPercentileRankScaler`, `CSStandardScaler`, `CSTanhShrinker`, `CSWinsorizer` |
| `sklearn.preprocessing` | `KernelCenterer`, `MaxAbsScaler`, `MinMaxScaler`, `Normalizer`, `PowerTransformer`, `QuantileTransformer`, `RobustScaler`, `StandardScaler` |
| `sklego.preprocessing` | `ColumnCapper` |
| `skrub` | `SquashingScaler` |

## 4. Feature engineering (fit and transform)

| Library or module | Feature engineering (fit and transform) |
| --- | --- |
| `category_encoders` | `BackwardDifferenceEncoder`, `BaseNEncoder`, `BinaryEncoder`, `CatBoostEncoder`, `CountEncoder`, `CountTargetEncoder`, `GLMMEncoder`, `GrayEncoder`, `HashingEncoder`, `HelmertEncoder`, `JamesSteinEncoder`, `LeaveOneOutEncoder`, `MEstimateEncoder`, `MultiHotEncoder`, `OneHotEncoder`, `OrdinalEncoder`, `PolynomialEncoder`, `QuantileEncoder`, `RankHotEncoder`, `SumEncoder`, `SummaryEncoder`, `TargetEncoder`, `WOEEncoder` |
| `category_encoders.wrapper` | `NestedCVWrapper`, `PolynomialWrapper` |
| `feature_engine.creation` | `CyclicalFeatures`, `DecisionTreeFeatures`, `GeoDistanceFeatures`, `MathFeatures`, `RelativeFeatures` |
| `feature_engine.datetime` | `DatetimeFeatures`, `DatetimeOrdinal`, `DatetimeSubtraction` |
| `feature_engine.discretisation` | `ArbitraryDiscretiser`, `DecisionTreeDiscretiser`, `EqualFrequencyDiscretiser`, `EqualWidthDiscretiser`, `GeometricWidthDiscretiser` |
| `feature_engine.encoding` | `CountFrequencyEncoder`, `DecisionTreeEncoder`, `MeanEncoder`, `OneHotEncoder`, `OrdinalEncoder`, `RareLabelEncoder`, `StringSimilarityEncoder`, `WoEEncoder` |
| `feature_engine.imputation` | `AddMissingIndicator` |
| `feature_engine.text` | `TextFeatures` |
| `feature_engine.timeseries.forecasting` | `ExpandingWindowFeatures`, `LagFeatures`, `WindowFeatures` |
| `feature_engine.wrappers` | `SklearnTransformerWrapper` |
| `sklearn.cluster` | `FeatureAgglomeration` |
| `sklearn.cross_decomposition` | `CCA`, `PLSCanonical`, `PLSRegression`, `PLSSVD` |
| `sklearn.decomposition` | `DictionaryLearning`, `FactorAnalysis`, `FastICA`, `IncrementalPCA`, `KernelPCA`, `LatentDirichletAllocation`, `MiniBatchDictionaryLearning`, `MiniBatchNMF`, `MiniBatchSparsePCA`, `NMF`, `PCA`, `SparseCoder`, `SparsePCA`, `TruncatedSVD` |
| `sklearn.ensemble` | `RandomTreesEmbedding` |
| `sklearn.feature_extraction` | `DictVectorizer`, `FeatureHasher` |
| `sklearn.feature_extraction.image` | `PatchExtractor` |
| `sklearn.feature_extraction.text` | `CountVectorizer`, `HashingVectorizer`, `TfidfTransformer`, `TfidfVectorizer` |
| `sklearn.impute` | `MissingIndicator` |
| `sklearn.kernel_approximation` | `AdditiveChi2Sampler`, `Nystroem`, `PolynomialCountSketch`, `RBFSampler`, `SkewedChi2Sampler` |
| `sklearn.manifold` | `Isomap`, `LocallyLinearEmbedding` |
| `sklearn.neighbors` | `KNeighborsTransformer`, `NeighborhoodComponentsAnalysis`, `RadiusNeighborsTransformer` |
| `sklearn.neural_network` | `BernoulliRBM` |
| `sklearn.preprocessing` | `Binarizer`, `FunctionTransformer`, `KBinsDiscretizer`, `OneHotEncoder`, `OrdinalEncoder`, `PolynomialFeatures`, `SplineTransformer`, `TargetEncoder` |
| `sklearn.random_projection` | `GaussianRandomProjection`, `SparseRandomProjection` |
| `sklego.meta` | `EstimatorTransformer`, `GroupedTransformer` |
| `sklego.preprocessing` | `DictMapper`, `FormulaicTransformer`, `InformationFilter`, `IntervalEncoder`, `LinearEmbedder`, `MonotonicSplineTransformer`, `OrthogonalTransformer`, `RandomAdder`, `RepeatingBasisFunction` |
| `skrub` | `AggJoiner`, `AggTarget`, `ApplyToCols`, `CatEncoder`, `DatetimeEncoder`, `DurationToFloat`, `GapEncoder`, `InterpolationJoiner`, `Joiner`, `LLMEncoder`, `MinHashEncoder`, `MultiAggJoiner`, `SessionEncoder`, `SimilarityEncoder`, `StringEncoder`, `TableVectorizer`, `ToCategorical`, `ToDatetime`, `ToFloat` |

## 5. Estimator wrappers and meta-estimators

| Library or module | Estimator wrappers and meta-estimators |
| --- | --- |
| `feature_engine.pipeline` | `Pipeline` |
| `skfolio.linear_model` | `CSLinearRegressorWrapper` |
| `sklearn.compose` | `ColumnTransformer`, `TransformedTargetRegressor` |
| `sklearn.frozen` | `FrozenEstimator` |
| `sklearn.model_selection` | `FixedThresholdClassifier` |
| `sklearn.multiclass` | `OneVsOneClassifier`, `OneVsRestClassifier`, `OutputCodeClassifier` |
| `sklearn.multioutput` | `ClassifierChain`, `MultiOutputClassifier`, `MultiOutputRegressor`, `RegressorChain` |
| `sklearn.pipeline` | `FeatureUnion`, `Pipeline` |
| `sklearn.semi_supervised` | `SelfTrainingClassifier` |
| `sklego.meta` | `ConfusionBalancer`, `DecayEstimator`, `GroupedClassifier`, `GroupedPredictor`, `GroupedRegressor`, `HierarchicalClassifier`, `HierarchicalPredictor`, `HierarchicalRegressor`, `OrdinalClassifier`, `OutlierClassifier`, `RegressionOutlierDetector`, `SubjectiveClassifier`, `Thresholder`, `ZeroInflatedRegressor` |
| `sklego.pipeline` | `DebugPipeline` |
| `skrub` | `DataOp`, `SkrubLearner`, `XySkrubLearner` |

## 6. Linear models

| Library or module | Linear models |
| --- | --- |
| `glum` | `GeneralizedLinearRegressor`, `GeneralizedLinearRegressorCV` |
| `linearmodels` | `AbsorbingLS`, `BetweenOLS`, `FamaMacBeth`, `FirstDifferenceOLS`, `IV2SLS`, `IV3SLS`, `IVGMM`, `IVGMMCUE`, `IVJIVE`, `IVLIML`, `IVSystemGMM`, `LinearFactorModel`, `LinearFactorModelGMM`, `OLS`, `PanelOLS`, `PooledOLS`, `RandomEffects`, `SUR`, `TradedFactorModel` |
| `skfolio.linear_model` | `CSLinearRegression` |
| `sklearn.linear_model` | `ARDRegression`, `BayesianRidge`, `ElasticNet`, `ElasticNetCV`, `GammaRegressor`, `HuberRegressor`, `Lars`, `LarsCV`, `Lasso`, `LassoCV`, `LassoLars`, `LassoLarsCV`, `LassoLarsIC`, `LinearRegression`, `LogisticRegression`, `LogisticRegressionCV`, `MultiTaskElasticNet`, `MultiTaskElasticNetCV`, `MultiTaskLasso`, `MultiTaskLassoCV`, `OrthogonalMatchingPursuit`, `OrthogonalMatchingPursuitCV`, `PassiveAggressiveClassifier`, `PassiveAggressiveRegressor`, `Perceptron`, `PoissonRegressor`, `QuantileRegressor`, `RANSACRegressor`, `Ridge`, `RidgeCV`, `RidgeClassifier`, `RidgeClassifierCV`, `SGDClassifier`, `SGDRegressor`, `TheilSenRegressor`, `TweedieRegressor` |
| `sklego.linear_model` | `DeadZoneRegressor`, `DemographicParityClassifier`, `EqualOpportunityClassifier`, `ImbalancedLinearRegression`, `LADRegression`, `LowessRegression`, `ProbWeightRegression`, `QuantileRegression` |
| `statsmodels.api` | `BinomialBayesMixedGLM`, `ConditionalLogit`, `ConditionalMNLogit`, `ConditionalPoisson`, `GEE`, `GLM`, `GLMGam`, `GLS`, `GLSAR`, `GeneralizedPoisson`, `Logit`, `MNLogit`, `MixedLM`, `NegativeBinomial`, `NegativeBinomialP`, `NominalGEE`, `OLS`, `OrdinalGEE`, `PHReg`, `Poisson`, `PoissonBayesMixedGLM`, `Probit`, `QuantReg`, `RLM`, `RecursiveLS`, `WLS`, `ZeroInflatedGeneralizedPoisson`, `ZeroInflatedNegativeBinomialP`, `ZeroInflatedPoisson` |
| `statsmodels.miscmodels.api` | `PoissonGMLE`, `PoissonOffsetGMLE`, `PoissonZiGMLE`, `TLinearModel` |
| `statsmodels.miscmodels.ordinal_model` | `OrderedModel` |
| `statsmodels.regression.rolling` | `RollingOLS`, `RollingWLS` |

## 7. Regression models (non-linear)

| Library or module | Regression models (non-linear) |
| --- | --- |
| `feature_engine.selection.target_mean_selection` | `TargetMeanRegressor` |
| `lightgbm` | `LGBMRanker`, `LGBMRegressor` |
| `quantile_forest` | `ExtraTreesQuantileRegressor`, `RandomForestQuantileRegressor` |
| `sklearn.dummy` | `DummyRegressor` |
| `sklearn.ensemble` | `AdaBoostRegressor`, `BaggingRegressor`, `ExtraTreesRegressor`, `GradientBoostingRegressor`, `HistGradientBoostingRegressor`, `RandomForestRegressor`, `StackingRegressor`, `VotingRegressor` |
| `sklearn.gaussian_process` | `GaussianProcessRegressor` |
| `sklearn.isotonic` | `IsotonicRegression` |
| `sklearn.kernel_ridge` | `KernelRidge` |
| `sklearn.neighbors` | `KNeighborsRegressor`, `RadiusNeighborsRegressor` |
| `sklearn.neural_network` | `MLPRegressor` |
| `sklearn.svm` | `LinearSVR`, `NuSVR`, `SVR` |
| `sklearn.tree` | `DecisionTreeRegressor`, `ExtraTreeRegressor` |
| `sklego.dummy` | `RandomRegressor` |
| `xgboost` | `XGBRFRegressor`, `XGBRanker`, `XGBRegressor` |

## 8. Classification models (non-linear)

| Library or module | Classification models (non-linear) |
| --- | --- |
| `feature_engine.selection.target_mean_selection` | `TargetMeanClassifier` |
| `lightgbm` | `LGBMClassifier` |
| `sklearn.discriminant_analysis` | `LinearDiscriminantAnalysis`, `QuadraticDiscriminantAnalysis` |
| `sklearn.dummy` | `DummyClassifier` |
| `sklearn.ensemble` | `AdaBoostClassifier`, `BaggingClassifier`, `ExtraTreesClassifier`, `GradientBoostingClassifier`, `HistGradientBoostingClassifier`, `RandomForestClassifier`, `StackingClassifier`, `VotingClassifier` |
| `sklearn.gaussian_process` | `GaussianProcessClassifier` |
| `sklearn.naive_bayes` | `BernoulliNB`, `CategoricalNB`, `ComplementNB`, `GaussianNB`, `MultinomialNB` |
| `sklearn.neighbors` | `KNeighborsClassifier`, `NearestCentroid`, `RadiusNeighborsClassifier` |
| `sklearn.neural_network` | `MLPClassifier` |
| `sklearn.semi_supervised` | `LabelPropagation`, `LabelSpreading` |
| `sklearn.svm` | `LinearSVC`, `NuSVC`, `SVC` |
| `sklearn.tree` | `DecisionTreeClassifier`, `ExtraTreeClassifier` |
| `sklego.mixture` | `BayesianGMMClassifier`, `GMMClassifier` |
| `sklego.naive_bayes` | `BayesianGaussianMixtureNB`, `GaussianMixtureNB` |
| `sklego.neighbors` | `BayesianKernelDensityClassifier` |
| `xgboost` | `XGBClassifier`, `XGBRFClassifier` |

## 9. Cleaning, imputation, and column selection

| Library or module | Cleaning, imputation, and column selection |
| --- | --- |
| `feature_engine.imputation` | `ArbitraryNumberImputer`, `CategoricalImputer`, `DropMissingData`, `EndTailImputer`, `MeanMedianImputer`, `RandomSampleImputer` |
| `feature_engine.outliers` | `OutlierTrimmer` |
| `feature_engine.preprocessing` | `MatchCategories`, `MatchVariables` |
| `sklearn.compose` | `make_column_selector` |
| `sklearn.impute` | `IterativeImputer`, `KNNImputer`, `SimpleImputer` |
| `sklearn.preprocessing` | `LabelBinarizer`, `LabelEncoder`, `MultiLabelBinarizer` |
| `sklego.preprocessing` | `ColumnDropper`, `ColumnSelector`, `IdentityTransformer`, `OutlierRemover`, `PandasTypeSelector`, `TypeSelector` |
| `skrub` | `Cleaner`, `Drop`, `DropCols`, `SelectCols` |
| `skrub.selectors` | `Filter`, `NameFilter`, `Selector` |

## 10. Feature selection

| Library or module | Feature selection |
| --- | --- |
| `feature_engine.selection` | `DropConstantFeatures`, `DropCorrelatedFeatures`, `DropDuplicateFeatures`, `DropFeatures`, `DropHighPSIFeatures`, `MRMR`, `ProbeFeatureSelection`, `RecursiveFeatureAddition`, `RecursiveFeatureElimination`, `SelectByInformationValue`, `SelectByShuffling`, `SelectBySingleFeaturePerformance`, `SelectByTargetMeanPerformance`, `SmartCorrelatedSelection` |
| `skfolio.pre_selection` | `DropCorrelated`, `DropZeroVariance`, `SelectComplete`, `SelectKExtremes`, `SelectNonDominated`, `SelectNonExpiring` |
| `sklearn.feature_selection` | `GenericUnivariateSelect`, `RFE`, `RFECV`, `SelectFdr`, `SelectFpr`, `SelectFromModel`, `SelectFwe`, `SelectKBest`, `SelectPercentile`, `SequentialFeatureSelector`, `VarianceThreshold` |
| `sklego.feature_selection` | `MaximumRelevanceMinimumRedundancy` |
| `skrub` | `DropSimilar`, `DropUninformative` |

## 11. Unsupervised, clustering, and outlier detection

| Library or module | Unsupervised, clustering, and outlier detection |
| --- | --- |
| `skfolio.cluster` | `HierarchicalClustering` |
| `skfolio.seriation` | `HierarchicalSeriation`, `SpectralSeriation` |
| `sklearn.cluster` | `AffinityPropagation`, `AgglomerativeClustering`, `Birch`, `BisectingKMeans`, `DBSCAN`, `HDBSCAN`, `KMeans`, `MeanShift`, `MiniBatchKMeans`, `OPTICS`, `SpectralBiclustering`, `SpectralClustering`, `SpectralCoclustering` |
| `sklearn.covariance` | `EllipticEnvelope`, `EmpiricalCovariance`, `GraphicalLasso`, `GraphicalLassoCV`, `LedoitWolf`, `MinCovDet`, `OAS`, `ShrunkCovariance` |
| `sklearn.ensemble` | `IsolationForest` |
| `sklearn.linear_model` | `SGDOneClassSVM` |
| `sklearn.manifold` | `ClassicalMDS`, `MDS`, `SpectralEmbedding`, `TSNE` |
| `sklearn.mixture` | `BayesianGaussianMixture`, `GaussianMixture` |
| `sklearn.neighbors` | `BallTree`, `KDTree`, `KernelDensity`, `LocalOutlierFactor`, `NearestNeighbors` |
| `sklearn.svm` | `OneClassSVM` |
| `sklego.decomposition` | `PCAOutlierDetection`, `UMAPOutlierDetection` |
| `sklego.mixture` | `BayesianGMMOutlierDetector`, `GMMOutlierDetector` |

## 12. Calibration, conformal prediction, and risk control

| Library or module | Calibration, conformal prediction, and risk control |
| --- | --- |
| `mapie.calibration` | `TopLabelCalibrator`, `VennAbers`, `VennAbersCalibrator`, `VennAbersMultiClass` |
| `mapie.classification` | `CrossConformalClassifier`, `EnsembleClassifier`, `RAPSConformityScore`, `SplitConformalClassifier` |
| `mapie.conditional_conformal_prediction` | `ConditionalSplitConformalClassifier`, `ConditionalSplitConformalRegressor` |
| `mapie.conformity_scores` | `APSConformityScore`, `AbsoluteConformityScore`, `AbsoluteQuantileRegressionScore`, `GammaConformityScore`, `LACConformityScore`, `NaiveConformityScore`, `QuantileRegressionScore`, `ResidualNormalisedScore`, `StdConformityScore`, `TopKConformityScore` |
| `mapie.estimator.regressor` | `EnsembleRegressor`, `EnsembleStdRegressor` |
| `mapie.exchangeability_testing` | `FixedDatasetExchangeabilityTest`, `OnlineExchangeabilityTest`, `OnlineMartingaleTest`, `PValuePermutationTest`, `RiskMonitoring`, `SequentialMonteCarloTest` |
| `mapie.exchangeability_testing.bounds` | `GammaExponentialMixtureBound` |
| `mapie.exchangeability_testing.permutations` | `MaxSplitMeanDifferenceTestStatistic` |
| `mapie.experimental` | `MultivariateResidualNormalisedScore` |
| `mapie.experimental.conformity_scores.bounds.utils` | `RobustCovarianceHead`, `SimpleTabularMLP`, `Trainer` |
| `mapie.regression` | `ConformalizedQuantileRegressor`, `CrossConformalRegressor`, `CrossConformalizedQuantileRegressor`, `JackknifeAfterBootstrapRegressor`, `SplitConformalRegressor`, `TimeSeriesRegressor` |
| `mapie.risk_control` | `BinaryClassificationController`, `BinaryClassificationRisk`, `BinaryRisk`, `ContinuousRisk`, `FWERBonferroniCorrection`, `FWERBonferroniHolm`, `FWERFixedSequenceTesting`, `MultiClassificationLTTController`, `MultiLabelClassificationController`, `RiskLoss`, `SemanticSegmentationController` |
| `mapie.risk_control.adaptive_conformal_risk_control` | `ConditionalExpectedRiskController` |
| `mapie.risk_control.risks` | `ClassSpecificRisk` |
| `sklearn.calibration` | `CalibratedClassifierCV` |

## 13. Feature explanation and interpretability

| Library or module | Feature explanation and interpretability |
| --- | --- |
| `effector` | `ALE`, `CALM`, `CalmSequence`, `DerPDP`, `FeatureEffect`, `PDP`, `RHALE`, `Rule`, `ShapDP` |
| `effector.axis_partitioning` | `Agglomerative`, `Constraints`, `DynamicProgramming`, `Fixed`, `Quantile` |
| `effector.proposers` | `CandidateSplit`, `CategoricalMultiway`, `CategoricalOneVsRest`, `CategoricalOrdered`, `CategoricalSubsets`, `ContinuousQuantiles`, `ContinuousThreshold`, `SearchContext` |
| `effector.rules` | `Condition`, `Interval`, `LevelSet` |
| `effector.space_partitioning` | `Best`, `BestLevelWise` |
| `fippy` | `Explainer`, `FeatureGroup` |
| `fippy.backend.estimators` | `GaussianConditionalEstimator` |
| `fippy.samplers` | `GaussianSampler`, `PermutationSampler` |
| `shap` | `ActionOptimizer`, `AdditiveExplainer`, `CoalitionExplainer`, `DeepExplainer`, `ExactExplainer`, `Explainer`, `GradientExplainer`, `KernelExplainer`, `LinearExplainer`, `PartitionExplainer`, `PermutationExplainer`, `SamplingExplainer`, `TreeExplainer` |
| `shap.actions` | `Action` |
| `shap.explainers.pytree` | `Tree`, `TreeExplainer` |
| `shap.maskers` | `Composite`, `Fixed`, `FixedComposite`, `Image`, `Impute`, `Independent`, `Masker`, `OutputComposite`, `Partition`, `Text` |
| `shap.models` | `Model`, `TeacherForcing`, `TextGeneration`, `TopKLM`, `TransformersPipeline` |
| `shap.other` | `Coefficient`, `LimeTabular`, `Maple`, `Random`, `TreeGain`, `TreeMaple` |

## 14. Time-series forecasting and transforms

| Library or module | Time-series forecasting and transforms |
| --- | --- |
| `coreforecast.lag_transforms` | `ExpandingMax`, `ExpandingMean`, `ExpandingMin`, `ExpandingQuantile`, `ExpandingStd`, `ExponentiallyWeightedMean`, `Lag`, `RollingMax`, `RollingMean`, `RollingMin`, `RollingQuantile`, `RollingStd`, `SeasonalRollingMax`, `SeasonalRollingMean`, `SeasonalRollingMin`, `SeasonalRollingQuantile`, `SeasonalRollingStd` |
| `coreforecast.scalers` | `AutoDifferences`, `AutoSeasonalDifferences`, `AutoSeasonalityAndDifferences`, `Difference`, `LocalBoxCoxScaler`, `LocalMinMaxScaler`, `LocalRobustScaler`, `LocalStandardScaler` |
| `hierarchicalforecast.core` | `HierarchicalReconciliation` |
| `hierarchicalforecast.methods` | `BottomUp`, `BottomUpSparse`, `ERM`, `HReconciler`, `MiddleOut`, `MiddleOutSparse`, `MinTrace`, `MinTraceSparse`, `OptimalCombination`, `TopDown`, `TopDownSparse` |
| `hierarchicalforecast.probabilistic_methods` | `Bootstrap`, `Conformal`, `Normality`, `PERMBU` |
| `mlforecast` | `MLForecast` |
| `mlforecast.auto` | `AutoCatboost`, `AutoElasticNet`, `AutoLasso`, `AutoLightGBM`, `AutoLinearRegression`, `AutoModel`, `AutoRandomForest`, `AutoRidge`, `AutoXGBoost` |
| `mlforecast.callbacks` | `SaveFeatures` |
| `mlforecast.core` | `TimeSeries` |
| `mlforecast.distributed` | `DistributedMLForecast` |
| `mlforecast.distributed.models.dask.lgb` | `DaskLGBMForecast` |
| `mlforecast.distributed.models.dask.xgb` | `DaskXGBForecast` |
| `mlforecast.distributed.models.ray.lgb` | `RayLGBMForecast` |
| `mlforecast.distributed.models.ray.xgb` | `RayXGBForecast` |
| `mlforecast.distributed.models.spark.lgb` | `SparkLGBMForecast` |
| `mlforecast.distributed.models.spark.xgb` | `SparkXGBForecast` |
| `mlforecast.lag_transforms` | `Combine`, `ExpandingMax`, `ExpandingMean`, `ExpandingMin`, `ExpandingQuantile`, `ExpandingStd`, `ExponentiallyWeightedMean`, `Lag`, `LookupLag`, `Offset`, `RollingMax`, `RollingMean`, `RollingMin`, `RollingQuantile`, `RollingStd`, `SeasonalRollingMax`, `SeasonalRollingMean`, `SeasonalRollingMin`, `SeasonalRollingQuantile`, `SeasonalRollingStd` |
| `mlforecast.pooled` | `PooledState` |
| `mlforecast.target_transforms` | `AutoDifferences`, `AutoSeasonalDifferences`, `AutoSeasonalityAndDifferences`, `Differences`, `GlobalSklearnTransformer`, `LocalBoxCox`, `LocalMinMaxScaler`, `LocalRobustScaler`, `LocalStandardScaler` |
| `mlforecast.utils` | `PredictionIntervals`, `TransferConformal` |
| `statsforecast` | `StatsForecast` |
| `statsforecast.adapters.prophet` | `AutoARIMAProphet` |
| `statsforecast.arima` | `AutoARIMA` |
| `statsforecast.distributed.fugue` | `FugueBackend` |
| `statsforecast.distributed.multiprocess` | `MultiprocessBackend` |
| `statsforecast.mfles` | `MFLES`, `OLS`, `Zeros` |
| `statsforecast.models` | `ADIDA`, `ARCH`, `ARIMA`, `AutoARIMA`, `AutoCES`, `AutoETS`, `AutoMFLES`, `AutoRegressive`, `AutoTBATS`, `AutoTheta`, `ConformalSeasonalPool`, `ConstantModel`, `CrostonClassic`, `CrostonOptimized`, `CrostonSBA`, `DynamicOptimizedTheta`, `DynamicTheta`, `GARCH`, `HistoricAverage`, `Holt`, `HoltWinters`, `IMAPA`, `MFLES`, `MSTL`, `NaNModel`, `Naive`, `OptimizedTheta`, `RandomWalkWithDrift`, `SeasonalExponentialSmoothing`, `SeasonalExponentialSmoothingOptimized`, `SeasonalNaive`, `SeasonalWindowAverage`, `SimpleExponentialSmoothing`, `SimpleExponentialSmoothingOptimized`, `SklearnModel`, `TBATS`, `TSB`, `Theta`, `WindowAverage`, `ZeroModel` |
| `statsforecast.ucm` | `LocalLevel`, `LocalLinearTrend`, `SmoothTrend`, `UCM` |
| `statsforecast.utils` | `ConformalIntervals` |
| `utilsforecast.model_selection` | `ParetoFrontier` |

## 15. Evaluation, reporting, and callbacks

| Library or module | Evaluation, reporting, and callbacks |
| --- | --- |
| `optuna_integration` | `CatBoostPruningCallback`, `CometCallback`, `FastAIV2PruningCallback`, `KerasPruningCallback`, `LightGBMPruningCallback`, `MLflowCallback`, `PyTorchIgnitePruningHandler`, `PyTorchLightningPruningCallback`, `ShapleyImportanceEvaluator`, `SkorchPruningCallback`, `TFKerasPruningCallback`, `TensorBoardCallback`, `TensorFlowPruningHook`, `TrackioCallback`, `WeightsAndBiasesCallback`, `XGBoostPruningCallback` |
| `sklearn.calibration` | `CalibrationDisplay` |
| `sklearn.callback` | `CallbackContext`, `ProgressBar`, `ScoringMonitor`, `ScoringMonitorLog` |
| `sklearn.inspection` | `DecisionBoundaryDisplay`, `PartialDependenceDisplay` |
| `sklearn.metrics` | `ConfusionMatrixDisplay`, `DetCurveDisplay`, `DistanceMetric`, `PrecisionRecallDisplay`, `PredictionErrorDisplay`, `RocCurveDisplay` |
| `sklearn.model_selection` | `LearningCurveDisplay`, `ValidationCurveDisplay` |
| `skore` | `CalibrationDisplay`, `ChecksSummaryDisplay`, `CoefficientsDisplay`, `ComparisonReport`, `ConfusionMatrixDisplay`, `CrossValidationReport`, `EstimatorReport`, `ImpurityDecreaseDisplay`, `MetricsSummaryDisplay`, `PermutationImportanceDisplay`, `PrecisionRecallCurveDisplay`, `PredictionErrorDisplay`, `Project`, `RocCurveDisplay`, `Summary`, `TableReportDisplay` |
| `skrub` | `TableReport` |

# Specialized modeling domains

Domain-specific modeling, solver, and support classes separated from the 15 core tabular and ML workflow tables above.

## Cross-validation iterators (statsmodels)

| Library or module | Cross-validation iterators (statsmodels) |
| --- | --- |
| `statsmodels.gam.gam_cross_validation.cross_validators` | `KFold` |
| `statsmodels.sandbox.tools.cross_val` | `KFold`, `KStepAhead`, `LeaveOneLabelOut`, `LeaveOneOut`, `LeavePOut` |

## Hyperparameter search support (optuna)

| Library or module | Hyperparameter search support (optuna) |
| --- | --- |
| `optuna` | `Trial` |
| `optuna.artifacts` | `Backoff`, `Boto3ArtifactStore`, `FileSystemArtifactStore`, `GCSArtifactStore` |
| `optuna.distributions` | `CategoricalDistribution`, `DiscreteUniformDistribution`, `FloatDistribution`, `IntDistribution`, `IntLogUniformDistribution`, `IntUniformDistribution`, `LogUniformDistribution`, `UniformDistribution` |
| `optuna.importance` | `FanovaImportanceEvaluator`, `MeanDecreaseImpurityImportanceEvaluator`, `PedAnovaImportanceEvaluator` |
| `optuna.pruners` | `HyperbandPruner`, `MedianPruner`, `NopPruner`, `PatientPruner`, `PercentilePruner`, `SuccessiveHalvingPruner`, `ThresholdPruner`, `WilcoxonPruner` |
| `optuna.samplers.nsgaii` | `BLXAlphaCrossover`, `PolynomialMutation`, `SBXCrossover`, `SPXCrossover`, `UNDXCrossover`, `UniformCrossover`, `VSBXCrossover` |
| `optuna.search_space` | `IntersectionSearchSpace` |
| `optuna.storages` | `GrpcStorageProxy`, `InMemoryStorage`, `JournalFileOpenLock`, `JournalFileSymlinkLock`, `RetryFailedTrialCallback`, `RetryHeartbeatStaleTrialCallback` |
| `optuna.storages.journal` | `JournalFileOpenLock`, `JournalFileSymlinkLock` |
| `optuna.study` | `MaxTrialsCallback` |
| `optuna.terminator` | `BestValueStagnationEvaluator`, `CrossValidationErrorEvaluator`, `EMMREvaluator`, `MedianErrorEvaluator`, `RegretBoundEvaluator`, `StaticErrorEvaluator`, `Terminator`, `TerminatorCallback` |
| `optuna.terminator.improvement.emmr` | `LazyRandomState` |
| `optuna.trial` | `FixedTrial` |
| `optuna_integration` | `DaskStorage`, `TorchDistributedTrial` |

## Model building blocks (kernels, GLM distributions, and links)

| Library or module | Model building blocks (kernels, GLM distributions, and links) |
| --- | --- |
| `glum` | `BinomialDistribution`, `CloglogLink`, `GammaDistribution`, `GeneralizedHyperbolicSecant`, `IdentityLink`, `InverseGaussianDistribution`, `LogLink`, `LogitLink`, `NegativeBinomialDistribution`, `NormalDistribution`, `PoissonDistribution`, `TweedieDistribution`, `TweedieLink` |
| `sklearn.gaussian_process.kernels` | `CompoundKernel`, `ConstantKernel`, `DotProduct`, `ExpSineSquared`, `Exponentiation`, `Hyperparameter`, `Matern`, `PairwiseKernel`, `Product`, `RBF`, `RationalQuadratic`, `Sum`, `WhiteKernel` |

## Portfolio modeling and asset-panel estimators (skfolio)

| Library or module | Portfolio modeling and asset-panel estimators (skfolio) |
| --- | --- |
| `skfolio` | `FailedPortfolio`, `MultiPeriodPortfolio`, `Population`, `Portfolio` |
| `skfolio.alpha` | `AlphaForecastComparison`, `AlphaForecastEvaluation`, `EWSharpeOptimalAlpha`, `FixedWeightedAlpha`, `PredictorAlpha` |
| `skfolio.attribution` | `AssetBreakdown`, `AssetByFactorContribution`, `Attribution`, `Component`, `FactorBreakdown`, `FamilyBreakdown` |
| `skfolio.containers` | `AssetPanel`, `AssetPanelView`, `Field2D`, `Field3D`, `FieldCategorical`, `Graph`, `GraphSeries` |
| `skfolio.descriptor` | `AccrualsCashFlow`, `AnalystDispersionToPrice`, `AssetTurnover`, `AssetsGrowthRate`, `BookLeverage`, `BookToPrice`, `CapexToAssetsChangeInIntensity`, `CashFlowToAssets`, `CashFlowToPrice`, `ChangeInIntensity`, `ChangeToScale`, `DaysToCover`, `DebtToAssets`, `DividendToPrice`, `EWAmihudIlliquidity`, `EWDownsideBeta`, `EWDownsideVolatility`, `EWMacroSensitivity`, `EWMarketBeta`, `EWMomentum`, `EWResidualDownsideVolatility`, `EWResidualVolatility`, `EWShareTurnover`, `EWVolatility`, `EarningsChangeToPrice`, `EarningsToPrice`, `EbitdaToEnterpriseValue`, `ForwardDividendToPrice`, `ForwardEarningsToPrice`, `GrossMargin`, `GrossProfitability`, `GrowthRate`, `IssuanceGrowthRate`, `LogMarketCap`, `MarketLeverage`, `MaxReturn`, `Passthrough`, `ReturnOnAssets`, `ReturnOnEquity`, `Reversal`, `RollingMomentum`, `SalesGrowthRate`, `SalesToEnterpriseValue`, `SalesToPrice`, `ShareholderYield`, `ShortInterest` |
| `skfolio.distance` | `CovarianceDistance`, `DistanceCorrelation`, `GraphDistance`, `KendallDistance`, `MutualInformation`, `PearsonDistance`, `SpearmanDistance` |
| `skfolio.distribution` | `ClaytonCopula`, `Gaussian`, `GaussianCopula`, `GumbelCopula`, `IndependentCopula`, `JoeCopula`, `JohnsonSU`, `NormalInverseGaussian`, `StudentT`, `StudentTCopula`, `VineCopula` |
| `skfolio.factor_exposure` | `DerivedFactor`, `FixedWeightedFactor`, `GlobalFactor`, `OneHotCategoricalFactors` |
| `skfolio.model_selection` | `CovarianceForecastComparison`, `CovarianceForecastEvaluation` |
| `skfolio.moments` | `DenoiseCovariance`, `DetoneCovariance`, `EWCovariance`, `EWMu`, `EWVariance`, `EmpiricalCovariance`, `EmpiricalMu`, `EmpiricalVariance`, `EquilibriumMu`, `GeodesicShrinkageCovariance`, `GerberCovariance`, `GraphicalLassoCV`, `ImpliedCovariance`, `LedoitWolf`, `OAS`, `RegimeAdjustedEWCovariance`, `RegimeAdjustedEWVariance`, `ShrunkCovariance`, `ShrunkMu` |
| `skfolio.optimization` | `BenchmarkTracker`, `DistributionallyRobustCVaR`, `EqualWeighted`, `HierarchicalEqualRiskContribution`, `HierarchicalRiskParity`, `InverseVolatility`, `MaximumDiversification`, `MeanRisk`, `NestedClustersOptimization`, `Random`, `RiskBudgeting`, `SchurComplementary`, `StackingOptimization` |
| `skfolio.prior` | `BlackLitterman`, `CharacteristicsFactorModel`, `CovarianceSqrt`, `EmpiricalPrior`, `EntropyPooling`, `FactorModel`, `LoadingMatrixRegression`, `OpinionPooling`, `ReturnDistribution`, `SyntheticData`, `TimeSeriesFactorModel` |
| `skfolio.uncertainty_set` | `BootstrapCovarianceUncertaintySet`, `BootstrapMuUncertaintySet`, `CompactCovarianceUncertaintySet`, `EmpiricalCovarianceUncertaintySet`, `EmpiricalMuUncertaintySet`, `OrthogonalCovarianceUncertaintySet`, `OrthogonalMuUncertaintySet`, `UncertaintySet` |

## Econometrics, volatility, and covariance (arch, linearmodels)

| Library or module | Econometrics, volatility, and covariance (arch, linearmodels) |
| --- | --- |
| `arch.bootstrap` | `CircularBlockBootstrap`, `IIDBootstrap`, `IndependentSamplesBootstrap`, `LocalBlockBootstrap`, `MCS`, `MovingBlockBootstrap`, `RealityCheck`, `SPA`, `StationaryBootstrap`, `StepM` |
| `arch.bootstrap.base` | `MOONBootstrap` |
| `arch.bootstrap.multiple_comparison` | `MultipleComparison` |
| `arch.covariance.kernel` | `Andrews`, `Bartlett`, `Gallant`, `NeweyWest`, `Parzen`, `ParzenCauchy`, `ParzenGeometric`, `ParzenRiesz`, `QuadraticSpectral`, `TukeyHamming`, `TukeyHanning`, `TukeyParzen`, `ZeroLag` |
| `arch.covariance.var` | `PreWhitenedRecolored`, `VARModel` |
| `arch.unitroot` | `ADF`, `DFGLS`, `KPSS`, `PhillipsPerron`, `VarianceRatio`, `ZivotAndrews` |
| `arch.unitroot.cointegration` | `CanonicalCointegratingReg`, `DynamicOLS`, `FullyModifiedOLS` |
| `arch.univariate` | `APARCH`, `ARCH`, `ARCHInMean`, `ARX`, `ConstantMean`, `ConstantVariance`, `EGARCH`, `EWMAVariance`, `FIAPARCH`, `FIGARCH`, `FixedVariance`, `GARCH`, `HARCH`, `HARX`, `LS`, `MAMean`, `MIDASHyperbolic`, `NGARCH`, `Normal`, `RiskMetrics2006`, `SkewStudent`, `StudentsT`, `ZeroMean` |
| `linearmodels.asset_pricing.model` | `HeteroskedasticCovariance`, `HeteroskedasticWeight`, `KernelCovariance`, `KernelWeight` |
| `linearmodels.iv.absorbing` | `AbsorbingRegressor`, `ClusteredCovariance`, `HeteroskedasticCovariance`, `KernelCovariance` |
| `linearmodels.iv.data` | `IVData` |
| `linearmodels.iv.gmm` | `HeteroskedasticWeightMatrix`, `HomoskedasticCovariance`, `HomoskedasticWeightMatrix`, `IVGMMCovariance`, `KernelWeightMatrix`, `OneWayClusteredWeightMatrix` |
| `linearmodels.iv.model` | `IVFormulaParser` |
| `linearmodels.panel.covariance` | `ACCovariance`, `ClusteredCovariance`, `CovarianceManager`, `DriscollKraay`, `FamaMacBethCovariance`, `HeteroskedasticCovariance`, `HomoskedasticCovariance` |
| `linearmodels.panel.data` | `PanelData` |
| `linearmodels.panel.model` | `FInfo`, `PanelFormulaParser` |
| `linearmodels.panel.utility` | `PanelModelData` |
| `linearmodels.system.covariance` | `ClusteredCovariance`, `GMMHeteroskedasticCovariance`, `GMMHomoskedasticCovariance`, `GMMKernelCovariance`, `HeteroskedasticCovariance`, `HomoskedasticCovariance`, `KernelCovariance` |
| `linearmodels.system.gmm` | `HeteroskedasticWeightMatrix`, `HomoskedasticWeightMatrix`, `KernelWeightMatrix` |
| `linearmodels.system.model` | `LinearConstraint`, `SystemFormulaParser` |

## Statistical models, time series, and hypothesis tests (statsmodels)

| Library or module | Statistical models, time series, and hypothesis tests (statsmodels) |
| --- | --- |
| `statsmodels.api` | `BayesGaussMI`, `Factor`, `HurdleCountModel`, `MANOVA`, `MI`, `MICE`, `MICEData`, `MultivariateLS`, `PCA`, `QIF`, `SurvfuncRight`, `TruncatedLFNegativeBinomialP`, `TruncatedLFPoisson`, `VCSpec` |
| `statsmodels.api.cov_struct` | `Autoregressive`, `CategoricalCovStruct`, `CovStruct`, `Equivalence`, `Exchangeable`, `GlobalOddsRatio`, `Independence`, `Nested`, `NominalIndependence`, `OrdinalIndependence`, `Stationary`, `Unstructured` |
| `statsmodels.api.duration` | `CumIncidenceRight` |
| `statsmodels.api.emplike` | `ANOVA`, `DescStatMV`, `DescStatUV`, `ELOriginRegress`, `emplikeAFT` |
| `statsmodels.api.families` | `Binomial`, `Family`, `Gamma`, `Gaussian`, `InverseGaussian`, `NegativeBinomial`, `Poisson`, `Tweedie` |
| `statsmodels.api.families.links` | `CDFLink`, `CLogLog`, `Cauchy`, `Identity`, `InversePower`, `InverseSquared`, `Log`, `LogC`, `LogLog`, `Logit`, `NegativeBinomial`, `Power`, `Probit`, `Sqrt`, `cauchy`, `cloglog`, `identity`, `inverse_power`, `inverse_squared`, `log`, `logc`, `logit`, `loglog`, `nbinom`, `probit`, `sqrt` |
| `statsmodels.api.families.varfuncs` | `Binomial`, `NegativeBinomial`, `Power`, `VarianceFunction` |
| `statsmodels.api.gam` | `BSplines`, `CyclicCubicSplines` |
| `statsmodels.api.multivariate` | `CanCorr` |
| `statsmodels.api.nonparametric` | `EstimatorSettings`, `KDEMultivariate`, `KDEMultivariateConditional`, `KDEUnivariate`, `KernelCensoredReg`, `KernelReg` |
| `statsmodels.api.stats` | `AnovaRM`, `CompareMeans`, `DescrStatsW`, `Describe`, `FTestAnovaPower`, `FTestPower`, `FactoredPSDMatrix`, `GofChisquarePower`, `Mediation`, `NormalIndPower`, `NullDistribution`, `OaxacaBlinder`, `RegressionFDR`, `Runs`, `SquareTable`, `StratifiedTable`, `TTestIndPower`, `TTestPower`, `Table`, `Table2x2` |
| `statsmodels.api.tsa` | `AR`, `ARDL`, `ARIMA`, `ArmaProcess`, `AutoReg`, `DynamicFactor`, `DynamicFactorMQ`, `ETSModel`, `ExponentialSmoothing`, `Holt`, `LocalProjections`, `MarkovAutoregression`, `MarkovRegression`, `SARIMAX`, `STL`, `STLForecast`, `SVAR`, `SimpleExpSmoothing`, `UECM`, `UnobservedComponents`, `VAR`, `VARMAX`, `VECM` |
| `statsmodels.api.tsa.statespace` | `ExponentialSmoothing`, `Initialization`, `MLEModel` |
| `statsmodels.base.distributed_estimation` | `DistributedModel` |
| `statsmodels.base.model` | `GenericLikelihoodModel` |
| `statsmodels.discrete.count_model` | `GenericZeroInflated` |
| `statsmodels.discrete.diagnostic` | `CountDiagnostic`, `PoissonDiagnostic` |
| `statsmodels.discrete.discrete_model` | `BinaryModel`, `CountModel`, `DiscreteModel`, `MultinomialModel` |
| `statsmodels.discrete.truncated_model` | `TruncatedLFGeneralizedPoisson`, `TruncatedLFGeneric` |
| `statsmodels.distributions` | `BernsteinDistribution`, `BernsteinDistributionBV`, `BernsteinDistributionUV`, `ECDF`, `ECDFDiscrete`, `ExpandedNormal`, `MixtureDistribution`, `StepFunction` |
| `statsmodels.distributions.copula.api` | `ArchimedeanCopula`, `ClaytonCopula`, `CopulaDistribution`, `ExtremeValueCopula`, `FrankCopula`, `GaussianCopula`, `GumbelCopula`, `IndependenceCopula`, `StudentTCopula` |
| `statsmodels.distributions.copula.depfunc_ev` | `AsymBiLogistic`, `AsymLogistic`, `AsymMixed`, `AsymNegLogistic`, `HR`, `PickandDependence`, `TEV` |
| `statsmodels.distributions.copula.elliptical` | `EllipticalCopula` |
| `statsmodels.distributions.copula.transforms` | `TransfClayton`, `TransfFrank`, `TransfGumbel`, `TransfIndep`, `Transforms` |
| `statsmodels.distributions.discrete` | `DiscretizedCount`, `DiscretizedModel`, `genpoisson_p_gen`, `truncatednegbin_gen`, `truncatedpoisson_gen`, `zigeneralizedpoisson_gen`, `zinegativebinomial_gen`, `zipoisson_gen` |
| `statsmodels.duration.hazard_regression` | `PHSurvivalTime`, `rv_discrete_float` |
| `statsmodels.emplike.aft_el` | `OptAFT` |
| `statsmodels.gam.gam_penalties` | `MultivariateGamPenalty`, `Penalty`, `UnivariateGamPenalty` |
| `statsmodels.gam.generalized_additive_model` | `LogitGam` |
| `statsmodels.gam.smooth_basis` | `CubicSplines`, `GenericSmoothers`, `PolynomialSmoother`, `UnivariateBSplines`, `UnivariateCubicCyclicSplines`, `UnivariateCubicSplines`, `UnivariateGenericSmoother`, `UnivariatePolynomialSmoother` |
| `statsmodels.genmod.generalized_estimating_equations` | `Link`, `ParameterConstraint` |
| `statsmodels.genmod.qif` | `QIFAutoregressive`, `QIFCovariance`, `QIFExchangeable`, `QIFIndependence` |
| `statsmodels.imputation.mice` | `PatsyFormula` |
| `statsmodels.miscmodels.nonlinls` | `NonlinearLS` |
| `statsmodels.miscmodels.try_mlecov` | `MLEGLS` |
| `statsmodels.nonparametric.kernel_density` | `GenericKDE`, `LeaveOneOut` |
| `statsmodels.nonparametric.kernel_regression` | `TestRegCoefC`, `TestRegCoefD` |
| `statsmodels.othermod.api` | `BetaModel` |
| `statsmodels.regression.dimred` | `CovarianceReduction`, `PrincipalHessianDirections`, `SlicedAverageVarianceEstimation`, `SlicedInverseReg` |
| `statsmodels.regression.feasible_gls` | `GLSHet`, `GLSHet2` |
| `statsmodels.regression.mixed_linear_model` | `MixedLMParams` |
| `statsmodels.regression.process_regression` | `GaussianCovariance`, `ProcessCovariance`, `ProcessMLE` |
| `statsmodels.regression.rolling` | `RegressionModel`, `RollingStore` |
| `statsmodels.robust` | `CovDetMCD`, `CovDetMM`, `CovDetS`, `CovM`, `Huber`, `HuberScale`, `MScale`, `RLMDetS`, `RLMDetSMM` |
| `statsmodels.robust.norms` | `AndrewWave`, `Hampel`, `HuberT`, `LeastSquares`, `MQuantileNorm`, `RamsayE`, `RobustNorm`, `StudentT`, `TrimmedMean`, `TukeyBiweight`, `TukeyQuartic` |
| `statsmodels.sandbox.distributions.extras` | `ACSkewT_gen`, `ExpTransf_gen`, `LogTransf_gen`, `NormExpan_gen`, `SkewNorm2_gen`, `SkewNorm_gen`, `SquareFunc`, `TransfTwo_gen`, `Transf_gen` |
| `statsmodels.sandbox.distributions.mv_normal` | `BivariateNormal`, `MVElliptical`, `MVNormal`, `MVNormal0`, `MVT` |
| `statsmodels.sandbox.nonparametric.kernels` | `Biweight`, `Cosine`, `Cosine2`, `CustomKernel`, `Epanechnikov`, `Gaussian`, `NdKernel`, `Triangular`, `Tricube`, `Triweight`, `Uniform` |
| `statsmodels.sandbox.nonparametric.smoothers` | `KernelSmoother`, `PolySmoother` |
| `statsmodels.sandbox.panel.correlation_structures` | `ARCovariance` |
| `statsmodels.sandbox.panel.panel_short` | `ShortPanelGLS`, `ShortPanelGLS2` |
| `statsmodels.sandbox.panel.random_panel` | `PanelSample` |
| `statsmodels.sandbox.regression.gmm` | `DistQuantilesGMM`, `GMM`, `IV2SLS`, `IVGMM`, `LinearIVGMM`, `NonlinearIVGMM` |
| `statsmodels.sandbox.regression.penalized` | `TheilGLS` |
| `statsmodels.sandbox.stats.multicomp` | `GroupsStats`, `StepDown` |
| `statsmodels.sandbox.stats.runs` | `RunsProb`, `TotalRunsProb` |
| `statsmodels.sandbox.tsa.fftarma` | `ArmaFft` |
| `statsmodels.stats.contrast` | `Contrast` |
| `statsmodels.stats.correlation_tools` | `GaussianMultivariateKernel`, `MultivariateKernel` |
| `statsmodels.stats.descriptivestats` | `Description` |
| `statsmodels.stats.dist_dependence_measures` | `DistDependStat` |
| `statsmodels.stats.knockoff_regeffects` | `CorrelationEffects`, `ForwardEffects`, `OLSEffects`, `RegModelEffects`, `RegressionEffects` |
| `statsmodels.stats.multicomp` | `MultiComparison` |
| `statsmodels.stats.oneway` | `TrimmedMean` |
| `statsmodels.stats.outliers_influence` | `GLMInfluence`, `MLEInfluence`, `OLSInfluence` |
| `statsmodels.stats.power` | `FTestPowerF2`, `Power` |
| `statsmodels.stats.regularized_covariance` | `RegularizedInvCovariance` |
| `statsmodels.stats.tabledist` | `TableDist` |
| `statsmodels.treatment.treatment_effects` | `TreatmentEffect` |
| `statsmodels.tsa.arima.model` | `SARIMAXSpecification` |
| `statsmodels.tsa.arima.params` | `SARIMAXParams` |
| `statsmodels.tsa.arima_model` | `ARIMA`, `ARMA` |
| `statsmodels.tsa.base.tsa_model` | `TimeSeriesModel` |
| `statsmodels.tsa.descriptivestats` | `TsaDescriptive` |
| `statsmodels.tsa.deterministic` | `CalendarFourier`, `CalendarSeasonality`, `CalendarTimeTrend`, `DeterministicProcess`, `Fourier`, `Seasonality`, `TimeTrend` |
| `statsmodels.tsa.exponential_smoothing.base` | `StateSpaceMLEModel` |
| `statsmodels.tsa.forecasting.theta` | `ThetaModel` |
| `statsmodels.tsa.holtwinters.model` | `HoltWintersArgs` |
| `statsmodels.tsa.mlemodel` | `TSMLEModel` |
| `statsmodels.tsa.regime_switching.markov_switching` | `MarkovSwitching`, `MarkovSwitchingParams` |
| `statsmodels.tsa.seasonal` | `MSTL` |
| `statsmodels.tsa.statespace.dynamic_factor_mq` | `DynamicFactorMQStates`, `FactorBlock`, `QuarterlyAR1` |
| `statsmodels.tsa.statespace.kalman_filter` | `FrozenRepresentation`, `KalmanFilter`, `OptionWrapper`, `Representation` |
| `statsmodels.tsa.statespace.kalman_smoother` | `KalmanSmoother` |
| `statsmodels.tsa.statespace.mlemodel` | `SimulationSmoother` |
| `statsmodels.tsa.statespace.representation` | `MatrixWrapper` |
| `statsmodels.tsa.statespace.simulation_smoother` | `CFASimulationSmoother` |
| `statsmodels.tsa.varma_process` | `VarmaPoly` |
| `statsmodels.tsa.vector_ar.irf` | `ErrorBand`, `IRAnalysis` |
| `statsmodels.tsa.vector_ar.plotting` | `MPLConfigurator` |
| `statsmodels.tsa.vector_ar.svar_model` | `SVARProcess` |
| `statsmodels.tsa.vector_ar.var_model` | `FEVD`, `ForecastInterval`, `VARProcess` |
| `statsmodels.tsa.x13` | `SeriesSpec`, `Spec` |

## Convex optimization modeling and solvers (cvxpy)

| Library or module | Convex optimization modeling and solvers (cvxpy) |
| --- | --- |
| `cvxpy` | `AddExpression`, `CallbackParam`, `Constant`, `ExpCone`, `FiniteSet`, `GeoMean`, `GeoMeanApprox`, `MatrixFrac`, `Maximize`, `Minimize`, `MulExpression`, `NonNeg`, `NonPos`, `Objective`, `OpRelEntrConeQuad`, `PSD`, `Parameter`, `Pnorm`, `PnormApprox`, `PowCone3D`, `PowCone3DApprox`, `PowConeND`, `Power`, `PowerApprox`, `Problem`, `Prod`, `QuadForm`, `RelEntrConeQuad`, `SOC`, `Sum`, `Trace`, `Variable`, `Zero`, `abs`, `broadcast_to`, `ceil`, `condition_number`, `conj`, `conv`, `convolve`, `cummax`, `cumprod`, `cumsum`, `dist_ratio`, `dotsort`, `entr`, `exp`, `eye_minus_inv`, `floor`, `gen_lambda_max`, `gmatmul`, `hermitian_wrap`, `huber`, `imag`, `kl_div`, `kron`, `lambda_max`, `lambda_sum_largest`, `length`, `log`, `log1p`, `log_det`, `log_sum_exp`, `logistic`, `max`, `maximum`, `min`, `minimum`, `multiply`, `norm1`, `normNuc`, `norm_inf`, `one_minus_pos`, `perspective`, `pf_eigenvalue`, `psd_wrap`, `quad_over_lin`, `quantum_rel_entr`, `real`, `rel_entr`, `reshape`, `sigma_max`, `sign`, `skew_symmetric_wrap`, `sum_largest`, `suppfunc`, `symmetric_wrap`, `tr_inv`, `transpose`, `upper_tri`, `von_neumann_entr`, `xexp` |
| `cvxpy.atoms.affine.binary_operators` | `DivExpression` |
| `cvxpy.atoms.affine.concatenate` | `Concatenate` |
| `cvxpy.atoms.affine.diag` | `diag_mat`, `diag_vec` |
| `cvxpy.atoms.affine.hstack` | `Hstack` |
| `cvxpy.atoms.affine.index` | `index`, `special_index` |
| `cvxpy.atoms.affine.promote` | `Promote` |
| `cvxpy.atoms.affine.unary_operators` | `NegExpression` |
| `cvxpy.atoms.affine.vstack` | `Vstack` |
| `cvxpy.atoms.affine.wraps` | `Wrap`, `nonneg_wrap`, `nonpos_wrap`, `nsd_wrap` |
| `cvxpy.atoms.elementwise.logic` | `LogicExpression` |
| `cvxpy.atoms.quad_form` | `SymbolicQuadForm` |
| `cvxpy.atoms.suppfunc` | `SuppFuncAtom` |
| `cvxpy.constraints` | `Equality`, `Inequality`, `SvecPSD` |
| `cvxpy.logic` | `And`, `Not`, `Or`, `Xor` |
| `cvxpy.nlp` | `asinh`, `atanh`, `cos`, `normcdf`, `sin`, `sinh`, `tan`, `tanh` |
| `cvxpy.reductions.solvers.conic_solvers` | `CBC`, `CLARABEL`, `COPT`, `COSMO`, `CPLEX`, `CUCLARABEL`, `CUOPT`, `CVXOPT`, `DIFFCP`, `ECOS`, `ECOS_BB`, `GLOP`, `GLPK`, `GLPK_MI`, `GUROBI`, `HIGHS`, `KNITRO`, `MOREAU`, `MOSEK`, `NAG`, `PDLP`, `QOCO`, `SCIP`, `SCIPY`, `SCS`, `SDPA`, `XPRESS` |
| `cvxpy.reductions.solvers.conic_solvers.pdcs_conif` | `PDCS` |
| `cvxpy.reductions.solvers.nlp_solvers.copt_nlpif` | `COPT` |
| `cvxpy.reductions.solvers.nlp_solvers.ipopt_nlpif` | `IPOPT` |
| `cvxpy.reductions.solvers.nlp_solvers.knitro_nlpif` | `KNITRO` |
| `cvxpy.reductions.solvers.nlp_solvers.uno_nlpif` | `UNO` |
| `cvxpy.reductions.solvers.qp_solvers.copt_qpif` | `COPT` |
| `cvxpy.reductions.solvers.qp_solvers.cplex_qpif` | `CPLEX` |
| `cvxpy.reductions.solvers.qp_solvers.daqp_qpif` | `DAQP` |
| `cvxpy.reductions.solvers.qp_solvers.gurobi_qpif` | `GUROBI` |
| `cvxpy.reductions.solvers.qp_solvers.highs_qpif` | `HIGHS` |
| `cvxpy.reductions.solvers.qp_solvers.knitro_qpif` | `KNITRO` |
| `cvxpy.reductions.solvers.qp_solvers.mpax_qpif` | `MPAX` |
| `cvxpy.reductions.solvers.qp_solvers.osqp_qpif` | `OSQP` |
| `cvxpy.reductions.solvers.qp_solvers.piqp_qpif` | `PIQP` |
| `cvxpy.reductions.solvers.qp_solvers.proxqp_qpif` | `PROXQP` |
| `cvxpy.reductions.solvers.qp_solvers.qpalm_qpif` | `QPALM` |
| `cvxpy.reductions.solvers.qp_solvers.xpress_qpif` | `XPRESS` |
| `cvxpy.transforms` | `indicator` |
| `cvxpy.transforms.partial_optimize` | `PartialProblem` |

## Evolutionary and multi-objective optimization (pymoo)

| Library or module | Evolutionary and multi-objective optimization (pymoo) |
| --- | --- |
| `pymoo.algorithms.base.bracket` | `BracketSearch` |
| `pymoo.algorithms.base.genetic` | `GeneticAlgorithm` |
| `pymoo.algorithms.base.line` | `LineSearch`, `LineSearchProblem` |
| `pymoo.algorithms.base.local` | `LocalSearch` |
| `pymoo.algorithms.base.meta` | `MetaAlgorithm`, `MetaAlgorithm2` |
| `pymoo.algorithms.hyperparameters` | `HyperparameterProblem`, `MultiRun`, `SingleObjectiveSingleRun` |
| `pymoo.algorithms.moo.age` | `AGEMOEA`, `AGEMOEASurvival` |
| `pymoo.algorithms.moo.age2` | `AGEMOEA2`, `AGEMOEA2Survival` |
| `pymoo.algorithms.moo.cmopso` | `CMOPSO`, `CrowdingDistanceTournamentSurvival` |
| `pymoo.algorithms.moo.ctaea` | `CADASurvival`, `CTAEA`, `RestrictedMating` |
| `pymoo.algorithms.moo.dnsga2` | `DNSGA2` |
| `pymoo.algorithms.moo.gde3` | `GDE3`, `GDE32NN`, `GDE3MNN`, `GDE3PCD`, `NSDE` |
| `pymoo.algorithms.moo.kgb` | `KGB`, `NSGA2` |
| `pymoo.algorithms.moo.moead` | `MOEAD`, `NeighborhoodSelection`, `ParallelMOEAD` |
| `pymoo.algorithms.moo.mopso_cd` | `MOPSO_CD` |
| `pymoo.algorithms.moo.nsde` | `VariantDE` |
| `pymoo.algorithms.moo.nsder` | `NSDER`, `ReferenceDirectionSurvival` |
| `pymoo.algorithms.moo.nsga2` | `RankAndCrowdingSurvival` |
| `pymoo.algorithms.moo.nsga3` | `HyperplaneNormalization`, `NSGA3` |
| `pymoo.algorithms.moo.omni` | `LooseDominator`, `NeighborBasedTournamentSelection`, `OmniOptimizer`, `OmniOptimizerSurvival` |
| `pymoo.algorithms.moo.pinsga2` | `PINSGA2` |
| `pymoo.algorithms.moo.rnsga2` | `RNSGA2`, `RankAndModifiedCrowdingSurvival` |
| `pymoo.algorithms.moo.rnsga3` | `AspirationPointSurvival`, `RNSGA3` |
| `pymoo.algorithms.moo.rvea` | `APDSurvival`, `RVEA` |
| `pymoo.algorithms.moo.sms` | `LeastHypervolumeContributionSurvival`, `SMSEMOA` |
| `pymoo.algorithms.moo.spea2` | `SPEA2`, `SPEA2Survival` |
| `pymoo.algorithms.moo.unsga3` | `UNSGA3` |
| `pymoo.algorithms.soo.nonconvex.brkga` | `BRKGA`, `EliteBiasedSelection`, `EliteSurvival` |
| `pymoo.algorithms.soo.nonconvex.cmaes` | `BIPOPCMAES`, `CMAES`, `CMAESOutput`, `SimpleCMAES` |
| `pymoo.algorithms.soo.nonconvex.de` | `DE`, `FitnessSurvival`, `Variant` |
| `pymoo.algorithms.soo.nonconvex.direct` | `DIRECT` |
| `pymoo.algorithms.soo.nonconvex.es` | `ES` |
| `pymoo.algorithms.soo.nonconvex.g3pcx` | `G3PCX` |
| `pymoo.algorithms.soo.nonconvex.ga` | `BGA`, `GA` |
| `pymoo.algorithms.soo.nonconvex.ga_niching` | `EpsilonClearingSurvival`, `NicheGA`, `NicheOutput`, `NicheSingleObjectiveSpaceToleranceTermination`, `NicheTermination` |
| `pymoo.algorithms.soo.nonconvex.isres` | `ISRES` |
| `pymoo.algorithms.soo.nonconvex.nelder` | `NelderAndMeadTermination`, `NelderMead` |
| `pymoo.algorithms.soo.nonconvex.nrbo` | `FitnessSurvival`, `NRBO` |
| `pymoo.algorithms.soo.nonconvex.optuna` | `Optuna` |
| `pymoo.algorithms.soo.nonconvex.pattern` | `PatternSearch` |
| `pymoo.algorithms.soo.nonconvex.pso` | `PSO`, `PSOFuzzyOutput` |
| `pymoo.algorithms.soo.nonconvex.pso_ep` | `EPPSO`, `Swarm` |
| `pymoo.algorithms.soo.nonconvex.random_search` | `RandomSearch` |
| `pymoo.algorithms.soo.nonconvex.sres` | `SRES`, `StochasticRankingSurvival` |
| `pymoo.algorithms.soo.univariate` | `GoldenSectionSearch`, `QuadraticInterpolationSearch`, `WolfeSearch` |
| `pymoo.algorithms.soo.univariate.exp` | `ExponentialSearch` |
| `pymoo.constraints.adaptive` | `AttachConfigEvaluator` |
| `pymoo.constraints.as_obj` | `ConstraintsAsObjective` |
| `pymoo.constraints.as_penalty` | `ConstraintsAsPenalty` |
| `pymoo.constraints.eps` | `AdaptiveConstraintHandling`, `AdaptiveEpsilonConstraintHandling` |
| `pymoo.constraints.from_bounds` | `ConstraintsFromBounds` |
| `pymoo.decomposition.aasf` | `AASF` |
| `pymoo.decomposition.asf` | `ASF` |
| `pymoo.decomposition.pbi` | `PBI` |
| `pymoo.decomposition.perp_dist` | `PerpendicularDistance` |
| `pymoo.decomposition.tchebicheff` | `Tchebicheff` |
| `pymoo.decomposition.weighted_sum` | `WeightedSum` |
| `pymoo.experimental.algorithms.gde3` | `GDE3` |
| `pymoo.functions` | `FunctionLoader` |
| `pymoo.functions.standard.non_dominated_sorting` | `Tree` |
| `pymoo.gradient.automatic` | `AutomaticDifferentiation`, `ElementwiseAutomaticDifferentiation`, `ElementwiseEvaluationFunctionWithGradient` |
| `pymoo.gradient.grad_complex` | `ComplexNumberGradient` |
| `pymoo.gradient.toolbox.f2py.auxfuncs` | `throw_error` |
| `pymoo.gradient.toolbox.f2py.f2py2e` | `CombineIncludePaths` |
| `pymoo.gradient.toolbox.f2py.symbolic` | `Expr` |
| `pymoo.gradient.toolbox.ma` | `mvoid` |
| `pymoo.gradient.toolbox.ma.core` | `MaskedConstant`, `MaskedIterator` |
| `pymoo.gradient.toolbox.ma.extras` | `MAxisConcatenator`, `mr_class` |
| `pymoo.gradient.toolbox.ma.mrecords` | `MaskedRecords` |
| `pymoo.gradient.toolbox.polynomial` | `Chebyshev`, `Hermite`, `HermiteE`, `Laguerre`, `Legendre`, `Polynomial` |
| `pymoo.indicators.epsilon` | `Epsilon`, `EpsilonIndicator`, `EpsilonMultiplicative` |
| `pymoo.indicators.gd` | `DistanceIndicator`, `GD` |
| `pymoo.indicators.gd_plus` | `GDPlus` |
| `pymoo.indicators.hv` | `HV`, `Hypervolume` |
| `pymoo.indicators.hv.approximate` | `ApproximateHypervolume` |
| `pymoo.indicators.igd` | `IGD` |
| `pymoo.indicators.igd_plus` | `IGDPlus` |
| `pymoo.indicators.kktpm` | `KKTPM` |
| `pymoo.indicators.migd` | `MIGD` |
| `pymoo.indicators.rmetric` | `RMetric` |
| `pymoo.indicators.spacing` | `SpacingIndicator` |
| `pymoo.mcdm.compromise_programming` | `CompromiseProgramming` |
| `pymoo.mcdm.high_tradeoff` | `HighTradeoffPoints` |
| `pymoo.mcdm.pseudo_weights` | `PseudoWeights` |
| `pymoo.operators.control` | `AgeBasedTournamentSelection`, `BFM`, `ChoiceRandomMutation`, `EvolutionaryParameterControl`, `NoParameterControl`, `PM`, `ParameterControl`, `ParameterControlMating`, `RandomParameterControl`, `RoundingRepair`, `SBX`, `TournamentSelection`, `UX` |
| `pymoo.operators.crossover.binx` | `BX`, `BinomialCrossover` |
| `pymoo.operators.crossover.dex` | `DEM`, `DEX` |
| `pymoo.operators.crossover.erx` | `ERX`, `EdgeRecombinationCrossover` |
| `pymoo.operators.crossover.expx` | `ExponentialCrossover` |
| `pymoo.operators.crossover.hux` | `HUX`, `HalfUniformCrossover` |
| `pymoo.operators.crossover.nox` | `NoCrossover` |
| `pymoo.operators.crossover.ox` | `OrderCrossover` |
| `pymoo.operators.crossover.pcx` | `PCX`, `ParentCentricCrossover` |
| `pymoo.operators.crossover.pntx` | `PointCrossover`, `TwoPointCrossover` |
| `pymoo.operators.crossover.sbx` | `SimulatedBinaryCrossover` |
| `pymoo.operators.crossover.spx` | `SPX`, `SinglePointCrossover` |
| `pymoo.operators.crossover.ux` | `UniformCrossover` |
| `pymoo.operators.mutation.bitflip` | `BitflipMutation` |
| `pymoo.operators.mutation.gauss` | `GM`, `GaussianMutation` |
| `pymoo.operators.mutation.inversion` | `InversionMutation` |
| `pymoo.operators.mutation.nom` | `NoMutation` |
| `pymoo.operators.mutation.pm` | `PolynomialMutation` |
| `pymoo.operators.repair.bounce_back` | `BounceBackOutOfBoundsRepair` |
| `pymoo.operators.repair.inverse_penalty` | `InversePenaltyOutOfBoundsRepair` |
| `pymoo.operators.repair.to_bound` | `BoundsRepair`, `ToBoundOutOfBoundsRepair` |
| `pymoo.operators.repair.vtype` | `TypeRepair` |
| `pymoo.operators.sampling.lhs` | `LHS`, `LatinHypercubeSampling` |
| `pymoo.operators.sampling.rnd` | `BinaryRandomSampling`, `FloatRandomSampling`, `IntegerRandomSampling`, `PermutationRandomSampling` |
| `pymoo.operators.selection.des` | `DES` |
| `pymoo.operators.selection.rnd` | `RandomSelection` |
| `pymoo.operators.survival.rank_and_crowding` | `ConstrRankAndCrowding`, `RankAndCrowding` |
| `pymoo.operators.survival.rank_and_crowding.metrics` | `CrowdingDiversity`, `FuncionalDiversityMNN`, `FunctionalDiversity` |
| `pymoo.termination.collection` | `TerminationCollection` |
| `pymoo.termination.cv` | `ConstraintViolationTermination`, `DeltaToleranceTermination`, `UntilFeasibleTermination` |
| `pymoo.termination.default` | `DefaultMultiObjectiveTermination`, `DefaultSingleObjectiveTermination`, `DefaultTermination`, `MaximumFunctionCallTermination`, `MaximumGenerationTermination` |
| `pymoo.termination.fmin` | `MinimumFunctionValueTermination` |
| `pymoo.termination.ftol` | `MultiObjectiveSpaceTermination`, `MultiObjectiveSpaceTerminationWithRenormalization`, `SingleObjectiveSpaceTermination` |
| `pymoo.termination.indicator` | `IndicatorTermination` |
| `pymoo.termination.max_time` | `TimeBasedTermination` |
| `pymoo.termination.robust` | `RobustTermination` |
| `pymoo.termination.xtol` | `DesignSpaceTermination` |
| `pymoo.util.archive` | `Archive`, `MultiObjectiveArchive`, `NonDominatedSorting`, `RandomTruncation`, `SingleObjectiveArchive`, `SurvivalTruncation`, `Truncation`, `VoidArchive` |
| `pymoo.util.clearing` | `EpsilonClearing` |
| `pymoo.util.display.display` | `Display`, `ProgressBar` |
| `pymoo.util.display.multi` | `AverageConstraintViolation`, `Column`, `MinimumConstraintViolation`, `MultiObjectiveOutput`, `NumberOfNondominatedSolutions`, `Output` |
| `pymoo.util.display.output` | `NumberOfEvaluations`, `NumberOfGenerations` |
| `pymoo.util.display.single` | `SingleObjectiveOutput` |
| `pymoo.util.dominator` | `Dominator` |
| `pymoo.util.matlab_engine` | `MatlabEngine` |
| `pymoo.util.normalization` | `NoNormalization`, `Normalization`, `ObjectiveSpaceNormalization`, `PreNormalization`, `SimpleZeroToOneNormalization`, `ZeroToOneNormalization` |
| `pymoo.util.ref_dirs` | `IncrementalReferenceDirectionFactory`, `LayerwiseRieszEnergyReferenceDirectionFactory`, `MultiLayerReferenceDirectionFactory`, `ReductionBasedReferenceDirectionFactory`, `RieszEnergyReferenceDirectionFactory` |
| `pymoo.util.ref_dirs.das_dennis` | `DasDennis` |
| `pymoo.util.ref_dirs.energy` | `Adam`, `ConstructionBasedReferenceDirectionFactory` |
| `pymoo.util.ref_dirs.genetic_algorithm` | `ReferenceDirectionGA` |
| `pymoo.util.ref_dirs.optimizer` | `GradientDescent`, `Optimizer` |
| `pymoo.util.ref_dirs.sample_and_map` | `RandomSamplingAndMap` |
| `pymoo.util.reference_direction` | `ReferenceDirectionFactory`, `UniformReferenceDirectionFactory` |
| `pymoo.util.remote` | `Remote` |
| `pymoo.util.roulette` | `RouletteWheelSelection` |
| `pymoo.util.running_metric` | `RunningMetric`, `RunningMetricAnimation`, `SlidingWindow` |
| `pymoo.util.value_functions` | `OptimizeLinearVF`, `OptimizePolyVF` |
| `pymoo.util.vf_dominator` | `VFDominator` |
| `pymoo.visualization.app.pso` | `PSOAnimation` |
| `pymoo.visualization.fitness_landscape` | `FitnessLandscape` |
| `pymoo.visualization.heatmap` | `Heatmap` |
| `pymoo.visualization.pcp` | `PCP` |
| `pymoo.visualization.petal` | `Petal` |
| `pymoo.visualization.radar` | `Radar` |
| `pymoo.visualization.radviz` | `Radviz` |
| `pymoo.visualization.scatter` | `Scatter` |
| `pymoo.visualization.star_coordinate` | `StarCoordinate` |
| `pymoo.visualization.video.callback_video` | `AnimationCallback`, `ObjectiveSpaceAnimation` |
| `pymoo.visualization.video.one_var_one_obj` | `OneVariableOneObjectiveVisualization` |
| `pymoo.visualization.video.two_var_one_obj` | `TwoVariablesOneObjectiveVisualization` |

## Native and distributed gradient-boosting APIs (lightgbm, xgboost)

| Library or module | Native and distributed gradient-boosting APIs (lightgbm, xgboost) |
| --- | --- |
| `lightgbm` | `Booster`, `CVBooster`, `DaskLGBMClassifier`, `DaskLGBMRanker`, `DaskLGBMRegressor`, `Dataset`, `EvalResult`, `LGBMModel` |
| `lightgbm.callback` | `CallbackEnv` |
| `xgboost` | `Booster`, `DMatrix`, `ExtMemQuantileDMatrix`, `QuantileDMatrix`, `RabitTracker`, `XGBModel` |
| `xgboost.callback` | `CallbackContainer`, `EarlyStopping`, `EvaluationMonitor`, `LearningRateScheduler`, `TrainingCheckPoint` |
| `xgboost.collective` | `CommunicatorContext`, `Config` |
| `xgboost.core` | `Categories`, `SingleBatchInternalIter` |
| `xgboost.dask` | `CommunicatorContext`, `DaskDMatrix`, `DaskQuantileDMatrix`, `DaskScikitLearnBase`, `DaskXGBClassifier`, `DaskXGBRFClassifier`, `DaskXGBRFRegressor`, `DaskXGBRanker`, `DaskXGBRegressor` |
| `xgboost.dask.data` | `DaskPartitionIter` |
| `xgboost.data` | `ArrowTransformed`, `CudfTransformed`, `PandasTransformed` |
| `xgboost.federated` | `FederatedTracker` |
| `xgboost.spark` | `SparkXGBClassifier`, `SparkXGBClassifierModel`, `SparkXGBRanker`, `SparkXGBRankerModel`, `SparkXGBRegressor`, `SparkXGBRegressorModel` |
| `xgboost.spark.core` | `CommunicatorContext`, `HasArbitraryParamsDict`, `HasBaseMarginCol`, `HasContribPredictionCol`, `HasEnableSparseDataOptim`, `HasFeaturesCols`, `HasQueryIdCol`, `SparkXGBModelReader`, `SparkXGBModelWriter`, `SparkXGBReader`, `SparkXGBWriter`, `XGBoostTrainingSummary` |
| `xgboost.spark.data` | `PartIter` |
| `xgboost.training` | `CVPack` |

# Appendix: Benchmarks, results, and plumbing

Synthetic test problems, fitted result wrappers, base classes, mixins, enums, exceptions, warnings, and internal compiler plumbing excluded from workflow selection.

## Benchmarks, synthetic test problems, and datasets

| Library or module | Benchmarks, synthetic test problems, and datasets |
| --- | --- |
| `effector.datasets` | `AdultIncome`, `AirfoilSelfNoise`, `BikeSharing`, `IndependentUniform`, `MedicalCosts` |
| `effector.models` | `ConditionalCategorical`, `ConditionalInteraction`, `ConditionalInteraction4Regions`, `DoubleConditionalInteraction`, `GeneralInteraction` |
| `pymoo.problems.dyn` | `DynamicProblem`, `DynamicTestProblem`, `TimeSimulation` |
| `pymoo.problems.dynamic.cec2015` | `DIMP2`, `DynamicCEC2015`, `FDA2DEB`, `FDA4`, `FDA5`, `HE2`, `HE7`, `HE9`, `dMOP2`, `dMOP3` |
| `pymoo.problems.dynamic.df` | `DF`, `DF1`, `DF10`, `DF11`, `DF12`, `DF13`, `DF14`, `DF2`, `DF3`, `DF4`, `DF5`, `DF6`, `DF7`, `DF8`, `DF9` |
| `pymoo.problems.dynamic.misc` | `DIMP2b`, `DMOP2`, `FDA2_deb`, `HE2b`, `HE7b`, `HE9b` |
| `pymoo.problems.functional` | `FunctionalProblem` |
| `pymoo.problems.many` | `C1DTLZ1`, `C1DTLZ3`, `C2DTLZ2`, `C3DTLZ1`, `C3DTLZ4`, `ConvexDTLZ2`, `ConvexDTLZ4`, `ConvexProblem`, `DC1DTLZ1`, `DC1DTLZ3`, `DC2DTLZ1`, `DC2DTLZ3`, `DC3DTLZ1`, `DC3DTLZ3`, `DTLZ`, `DTLZ1`, `DTLZ2`, `DTLZ3`, `DTLZ4`, `DTLZ5`, `DTLZ6`, `DTLZ7`, `InvertedDTLZ1`, `ScaledDTLZ1`, `ScaledProblem`, `WFG`, `WFG1`, `WFG2`, `WFG3`, `WFG4`, `WFG5`, `WFG6`, `WFG7`, `WFG8`, `WFG9`, `ZCAT`, `ZCAT1`, `ZCAT10`, `ZCAT11`, `ZCAT12`, `ZCAT13`, `ZCAT14`, `ZCAT15`, `ZCAT16`, `ZCAT17`, `ZCAT18`, `ZCAT19`, `ZCAT2`, `ZCAT20`, `ZCAT3`, `ZCAT4`, `ZCAT5`, `ZCAT6`, `ZCAT7`, `ZCAT8`, `ZCAT9` |
| `pymoo.problems.multi` | `BNH`, `CTP`, `CTP1`, `CTP2`, `CTP3`, `CTP4`, `CTP5`, `CTP6`, `CTP7`, `CTP8`, `Carside`, `DASCMOP`, `DASCMOP1`, `DASCMOP2`, `DASCMOP3`, `DASCMOP4`, `DASCMOP5`, `DASCMOP6`, `DASCMOP7`, `DASCMOP8`, `DASCMOP9`, `Kursawe`, `MODAct`, `MW`, `MW1`, `MW10`, `MW11`, `MW12`, `MW13`, `MW14`, `MW2`, `MW3`, `MW4`, `MW5`, `MW6`, `MW7`, `MW8`, `MW9`, `OSY`, `SRN`, `TNK`, `Truss2D`, `WeldedBeam`, `ZDT`, `ZDT1`, `ZDT2`, `ZDT3`, `ZDT4`, `ZDT5`, `ZDT6` |
| `pymoo.problems.multi.clutch` | `Clutch` |
| `pymoo.problems.multi.csi` | `CSI` |
| `pymoo.problems.multi.omnitest` | `OmniTest` |
| `pymoo.problems.multi.sympart` | `SYMPART`, `SYMPARTRotated` |
| `pymoo.problems.multi.wrm` | `WRM` |
| `pymoo.problems.multi_to_single` | `MultiToSingleObjective` |
| `pymoo.problems.single` | `Ackley`, `CantileveredBeam`, `G`, `G1`, `G10`, `G11`, `G12`, `G13`, `G14`, `G15`, `G16`, `G17`, `G18`, `G19`, `G2`, `G20`, `G21`, `G22`, `G23`, `G24`, `G3`, `G4`, `G5`, `G6`, `G7`, `G8`, `G9`, `Griewank`, `Himmelblau`, `Knapsack`, `MultiObjectiveKnapsack`, `PressureVessel`, `Rastrigin`, `Rosenbrock`, `Schwefel`, `Sphere`, `Zakharov` |
| `pymoo.problems.single.flowshop_scheduling` | `FlowshopScheduling` |
| `pymoo.problems.single.mopta08` | `MOPTA08` |
| `pymoo.problems.single.multimodal` | `MultiModalSimple1`, `MultiModalSimple2` |
| `pymoo.problems.single.simple` | `SimpleMultiModal01` |
| `pymoo.problems.single.traveling_salesman` | `TravelingSalesman` |
| `pymoo.problems.static` | `StaticProblem` |
| `pymoo.problems.zero_to_one` | `ZeroToOne` |
| `pymoo.vendor.vendor_coco` | `COCOProblem` |
| `shap.benchmark` | `BenchmarkResult`, `ComputeTime`, `SequentialMasker` |
| `shap.benchmark.models` | `KerasWrap` |

## Results, summaries, and report containers

| Library or module | Results, summaries, and report containers |
| --- | --- |
| `arch.covariance.kernel` | `CovarianceEstimate` |
| `arch.unitroot` | `EngleGrangerTestResults` |
| `arch.unitroot.cointegration` | `CointegrationAnalysisResults`, `DynamicOLSResults`, `PhillipsOuliarisTestResults` |
| `arch.univariate` | `TrafficLightResult` |
| `arch.univariate.backtest` | `WaldTestStatistic` |
| `arch.univariate.base` | `ARCHModelFixedResult`, `ARCHModelForecast`, `ARCHModelForecastSimulation`, `ARCHModelResult` |
| `arch.univariate.volatility` | `VarianceForecast` |
| `cvxpy.problems.problem` | `SizeMetrics`, `SolveResult`, `SolverStats` |
| `cvxpy.reductions` | `Solution` |
| `effector` | `Partition`, `Region`, `Report` |
| `effector.ingestion` | `IngestResult` |
| `effector.report` | `FeatureReport` |
| `effector.space_partitioning` | `SplitEvaluation` |
| `fippy` | `ExplanationResult` |
| `hierarchicalforecast.utils` | `HierarchicalPlot` |
| `linearmodels.asset_pricing.model` | `GMMFactorModelResults`, `LinearFactorModelResults` |
| `linearmodels.compat.statsmodels` | `Summary` |
| `linearmodels.iv.results` | `AbsorbingLSResults`, `FirstStageResults`, `IVGMMResults`, `IVModelComparison`, `IVResults`, `OLSResults` |
| `linearmodels.panel.results` | `FamaMacBethResults`, `HausmanTestResults`, `PanelEffectsResults`, `PanelModelComparison`, `PanelResults`, `RandomEffectsResults` |
| `linearmodels.shared.hypotheses` | `WaldTestStatistic` |
| `linearmodels.system.results` | `GMMSystemResults`, `SystemEquationResult`, `SystemResults` |
| `mlforecast.conformal_prediction` | `TransferResult` |
| `optuna.artifacts` | `ArtifactMeta` |
| `optuna.study` | `StudySummary` |
| `optuna.trial` | `FrozenTrial` |
| `pymoo.core.plot` | `Plot` |
| `pymoo.core.result` | `Result` |
| `pymoo.util.value_functions` | `vfResults` |
| `shap` | `Cohorts`, `Explanation` |
| `statsforecast.arima` | `ARIMASummary`, `OptimResult` |
| `statsforecast.ces` | `results` |
| `statsmodels.api` | `ProbPlot` |
| `statsmodels.api.multivariate` | `FactorResults`, `MultivariateLSResults` |
| `statsmodels.api.tsa.filters` | `CycleTrendResult` |
| `statsmodels.api.tsa.statespace` | `MLEResults` |
| `statsmodels.base.distributed_estimation` | `DistributedResults` |
| `statsmodels.base.elastic_net` | `RegularizedResults`, `RegularizedResultsWrapper` |
| `statsmodels.base.model` | `GenericLikelihoodModelResults`, `LikelihoodModelResults`, `LikelihoodResultsWrapper`, `Results` |
| `statsmodels.base.wrapper` | `ResultsWrapper` |
| `statsmodels.discrete.conditional_models` | `ConditionalResults`, `ConditionalResultsWrapper` |
| `statsmodels.discrete.count_model` | `L1ZeroInflatedGeneralizedPoissonResults`, `L1ZeroInflatedGeneralizedPoissonResultsWrapper`, `L1ZeroInflatedNegativeBinomialResults`, `L1ZeroInflatedNegativeBinomialResultsWrapper`, `L1ZeroInflatedPoissonResults`, `L1ZeroInflatedPoissonResultsWrapper`, `ZeroInflatedGeneralizedPoissonResults`, `ZeroInflatedGeneralizedPoissonResultsWrapper`, `ZeroInflatedNegativeBinomialResults`, `ZeroInflatedNegativeBinomialResultsWrapper`, `ZeroInflatedPoissonResults`, `ZeroInflatedPoissonResultsWrapper`, `ZeroInflatedResults` |
| `statsmodels.discrete.discrete_margins` | `DiscreteMargins`, `Margins` |
| `statsmodels.discrete.discrete_model` | `BinaryResults`, `BinaryResultsWrapper`, `CountResults`, `CountResultsWrapper`, `DiscreteResults`, `GeneralizedPoissonResults`, `GeneralizedPoissonResultsWrapper`, `L1BinaryResults`, `L1BinaryResultsWrapper`, `L1CountResults`, `L1CountResultsWrapper`, `L1GeneralizedPoissonResults`, `L1GeneralizedPoissonResultsWrapper`, `L1MultinomialResults`, `L1MultinomialResultsWrapper`, `L1NegativeBinomialResults`, `L1NegativeBinomialResultsWrapper`, `L1PoissonResults`, `L1PoissonResultsWrapper`, `LogitResults`, `MultinomialResults`, `MultinomialResultsWrapper`, `NegativeBinomialPResults`, `NegativeBinomialPResultsWrapper`, `NegativeBinomialResults`, `NegativeBinomialResultsWrapper`, `OrderedResults`, `OrderedResultsWrapper`, `PoissonResults`, `PoissonResultsWrapper`, `ProbitResults` |
| `statsmodels.discrete.truncated_model` | `HurdleCountResults`, `HurdleCountResultsWrapper`, `L1HurdleCountResults`, `L1HurdleCountResultsWrapper`, `L1TruncatedLFGenericResults`, `L1TruncatedLFGenericResultsWrapper`, `TruncatedLFGenericResults`, `TruncatedLFGenericResultsWrapper`, `TruncatedLFPoissonResults`, `TruncatedNegativeBinomialResults` |
| `statsmodels.duration.hazard_regression` | `PHRegResults` |
| `statsmodels.emplike.aft_el` | `AFTResults` |
| `statsmodels.emplike.descriptive` | `EmpLikeTestResult` |
| `statsmodels.emplike.elanova` | `ANOVAResult` |
| `statsmodels.emplike.originregress` | `OriginResults` |
| `statsmodels.gam.generalized_additive_model` | `GLMGamResults`, `GLMGamResultsWrapper` |
| `statsmodels.genmod.bayes_mixed_glm` | `BayesMixedGLMResults` |
| `statsmodels.genmod.generalized_estimating_equations` | `GEEMargins`, `GEEResults`, `GEEResultsWrapper`, `NominalGEEResults`, `NominalGEEResultsWrapper`, `OrdinalGEEResults`, `OrdinalGEEResultsWrapper` |
| `statsmodels.genmod.generalized_linear_model` | `GLMResults`, `GLMResultsWrapper`, `PredictionResultsMean` |
| `statsmodels.genmod.qif` | `QIFResults`, `QIFResultsWrapper` |
| `statsmodels.graphics.functional` | `HdrResults` |
| `statsmodels.graphics.regressionplots` | `PartRegressPlotResult` |
| `statsmodels.imputation.bayes_mi` | `MIResults` |
| `statsmodels.imputation.mice` | `MICEResults` |
| `statsmodels.iolib` | `SimpleTable` |
| `statsmodels.iolib.summary` | `Summary` |
| `statsmodels.iolib.summary2` | `Summary` |
| `statsmodels.miscmodels.nonlinls` | `Results` |
| `statsmodels.miscmodels.ordinal_model` | `OrderedResults`, `OrderedResultsWrapper` |
| `statsmodels.multivariate.cancorr` | `CanCorrTestResults` |
| `statsmodels.multivariate.manova` | `MultivariateTestResults` |
| `statsmodels.multivariate.multivariate_ols` | `MultivariateLSResultsWrapper` |
| `statsmodels.nonparametric.kde` | `KDEResult` |
| `statsmodels.othermod.betareg` | `BetaResults`, `BetaResultsWrapper` |
| `statsmodels.regression.dimred` | `DimReductionResults`, `DimReductionResultsWrapper` |
| `statsmodels.regression.linear_model` | `CompareLRTestResult`, `ELTestResult`, `OLSResults`, `PredictionResults`, `RegressionResultsWrapper`, `YuleWalkerResult` |
| `statsmodels.regression.mixed_linear_model` | `MixedLMResults`, `MixedLMResultsWrapper` |
| `statsmodels.regression.process_regression` | `ProcessMLEResults` |
| `statsmodels.regression.quantile_regression` | `QuantRegResults` |
| `statsmodels.regression.recursive_ls` | `RecursiveLSResults`, `RecursiveLSResultsWrapper` |
| `statsmodels.regression.rolling` | `RegressionResults`, `RollingRegressionResults` |
| `statsmodels.robust.covariance` | `CovDetMCDResult`, `CovIterResult`, `CovMResult`, `CovOGKResult`, `CovStartingResult`, `CovTylerRegularizedResult`, `CovTylerResult`, `NaiveLedoitWolfResult` |
| `statsmodels.robust.resistant_linear_model` | `DetSStartResult` |
| `statsmodels.robust.robust_linear_model` | `RLMResults`, `RLMResultsWrapper` |
| `statsmodels.robust.scale` | `ScaleTrimmedResult` |
| `statsmodels.robust.tools` | `TuningSEstimatorMeanResult` |
| `statsmodels.sandbox.regression.gmm` | `GMMResults`, `IVGMMResults`, `IVRegressionResults` |
| `statsmodels.sandbox.regression.penalized` | `TheilRegressionResults` |
| `statsmodels.sandbox.stats.multicomp` | `TukeyHSDResults` |
| `statsmodels.stats.anova` | `AnovaResults` |
| `statsmodels.stats.base` | `AllPairsResults`, `HolderTuple` |
| `statsmodels.stats.contingency_tables` | `CochransQResult` |
| `statsmodels.stats.contrast` | `ContrastResults`, `MultiCompResult`, `WaldTestResults` |
| `statsmodels.stats.correlation_tools` | `CovNearestResult` |
| `statsmodels.stats.covariance` | `TransformCorrNormalResult` |
| `statsmodels.stats.diagnostic` | `GoldfeldQuandtResult`, `LMTestResult`, `NonNestedTestResult`, `PesaranTimmermannResult`, `ResultsStore` |
| `statsmodels.stats.diagnostic_gen` | `ChisquareBinningResult` |
| `statsmodels.stats.effect_size` | `NoncentralityChisquareResult`, `NoncentralityFResult`, `NoncentralityTResult` |
| `statsmodels.stats.gof` | `ChisquareResult` |
| `statsmodels.stats.inter_rater` | `KappaResults`, `ResultsBunch` |
| `statsmodels.stats.mediation` | `MediationResults` |
| `statsmodels.stats.meta_analysis` | `CombineResults`, `HomogeneityTestResult` |
| `statsmodels.stats.moment_helpers` | `Cov2CorrResult` |
| `statsmodels.stats.multitest` | `LocalFDRCorrectionResult` |
| `statsmodels.stats.multivariate` | `CovOnewayResult`, `CovTestResult`, `HotellingResult` |
| `statsmodels.stats.multivariate_tools` | `CCRankTestResult`, `CCStatsResult`, `PartialProjectResult` |
| `statsmodels.stats.nonparametric` | `JonckheereTerpstraResult`, `ProbSuperiorResult`, `RankCompareResult`, `RankPlacementsResult`, `SamplesizeRankCompareResult`, `TostProbSuperiorResult` |
| `statsmodels.stats.oaxaca` | `OaxacaResults` |
| `statsmodels.stats.oneway` | `AnovaResult`, `ConfintEffectSizeResult`, `EffectSizeFsquResult`, `EquivalenceOnewayResult`, `FstatEffectSizeResult`, `ScaleAnovaResult`, `ScaleEquivalenceResult`, `SimulatePowerEquivalenceResult` |
| `statsmodels.stats.proportion` | `KoopmanConfintResult`, `PairedNamConfintResult`, `PowerProportionsResult`, `Proportions2indepTestResult`, `ScoreTestProportionsResult`, `TostProportionsResult` |
| `statsmodels.stats.rates` | `NonequivalencePoissonResult`, `PoissonTest2indepResult`, `PoissonTestResult`, `PowerDiffResult`, `PowerEquivalenceResult`, `PowerNegbinRatioResult`, `PowerRatioResult`, `PowerResult`, `TostPoissonResult` |
| `statsmodels.treatment.treatment_effects` | `TreatmentEffectResults` |
| `statsmodels.tsa.ar_model` | `AROrderSelectionResults`, `ARResults`, `AutoRegResults`, `AutoRegResultsWrapper`, `InformationCriteria` |
| `statsmodels.tsa.ardl` | `ARDLOrderSelectionResults`, `ARDLResults`, `BoundsTestResult`, `UECMResults` |
| `statsmodels.tsa.ardl.model` | `ARDLResultsWrapper`, `UECMResultsWrapper` |
| `statsmodels.tsa.arima.estimators.gls` | `ARMAEstimationResult` |
| `statsmodels.tsa.arima.model` | `ARIMAResults`, `ARIMAResultsWrapper` |
| `statsmodels.tsa.arima_model` | `ARIMAResults`, `ARMAResults` |
| `statsmodels.tsa.base.prediction` | `PredictionResults` |
| `statsmodels.tsa.base.tsa_model` | `TimeSeriesModelResults`, `TimeSeriesResultsWrapper` |
| `statsmodels.tsa.exponential_smoothing.base` | `StateSpaceMLEResults` |
| `statsmodels.tsa.exponential_smoothing.ets` | `ETSResults`, `ETSResultsWrapper`, `PredictionResults`, `PredictionResultsWrapper` |
| `statsmodels.tsa.forecasting.stl` | `STLForecastResults` |
| `statsmodels.tsa.forecasting.theta` | `ThetaModelResults` |
| `statsmodels.tsa.holtwinters` | `HoltWintersResults` |
| `statsmodels.tsa.holtwinters.model` | `HoltWintersResultsWrapper` |
| `statsmodels.tsa.regime_switching.markov_autoregression` | `MarkovAutoregressionResults`, `MarkovAutoregressionResultsWrapper` |
| `statsmodels.tsa.regime_switching.markov_regression` | `MarkovRegressionResults`, `MarkovRegressionResultsWrapper` |
| `statsmodels.tsa.regime_switching.markov_switching` | `HamiltonFilterResults`, `KimSmootherResults`, `MarkovSwitchingResults`, `MarkovSwitchingResultsWrapper` |
| `statsmodels.tsa.seasonal` | `DecomposeResult` |
| `statsmodels.tsa.statespace.dynamic_factor` | `DynamicFactorResults`, `DynamicFactorResultsWrapper` |
| `statsmodels.tsa.statespace.dynamic_factor_mq` | `DynamicFactorMQResults` |
| `statsmodels.tsa.statespace.exponential_smoothing` | `ExponentialSmoothingResults`, `ExponentialSmoothingResultsWrapper` |
| `statsmodels.tsa.statespace.kalman_filter` | `FilterResults`, `PredictionResults` |
| `statsmodels.tsa.statespace.mlemodel` | `PredictionResults`, `PredictionResultsWrapper`, `SmootherResults` |
| `statsmodels.tsa.statespace.news` | `NewsResults` |
| `statsmodels.tsa.statespace.sarimax` | `SARIMAXResults`, `SARIMAXResultsWrapper` |
| `statsmodels.tsa.statespace.simulation_smoother` | `SimulationSmoothResults` |
| `statsmodels.tsa.statespace.structural` | `UnobservedComponentsResults`, `UnobservedComponentsResultsWrapper` |
| `statsmodels.tsa.statespace.varmax` | `MLEResultsWrapper`, `VARMAXResults`, `VARMAXResultsWrapper` |
| `statsmodels.tsa.stattools` | `ADFullerResult`, `AcfResult`, `BreakvarHeteroskedasticityResult`, `CcfResult`, `CointResult`, `DieboldMarianoResult`, `JackknifeResult`, `KPSSResult`, `LevinsonDurbinPacfResult`, `LevinsonDurbinResult`, `PacfBurgResult`, `PacfResult`, `PccfResult`, `QStatResult`, `RURResult` |
| `statsmodels.tsa.tsatools` | `LagmatResult` |
| `statsmodels.tsa.vector_ar.hypothesis_test_results` | `HypothesisTestResults` |
| `statsmodels.tsa.vector_ar.local_proj` | `LocalProjectionsResults` |
| `statsmodels.tsa.vector_ar.output` | `VARSummary` |
| `statsmodels.tsa.vector_ar.svar_model` | `SVARResults` |
| `statsmodels.tsa.vector_ar.var_model` | `NormalityTestResults`, `VARResults`, `VARResultsWrapper` |
| `statsmodels.tsa.vector_ar.vecm` | `CausalityTestResults`, `CointRankResults`, `JohansenTestResult`, `LagOrderResults`, `VECMResults`, `WhitenessTestResults` |
| `statsmodels.tsa.x13` | `X13ArimaAnalysisResult` |

## Plumbing, compiler internals, compat shims, base classes, enums, exceptions, and warnings

| Library or module | Plumbing, compiler internals, compat shims, base classes, enums, exceptions, and warnings |
| --- | --- |
| `arch.compat.numba` | `PerformanceWarning` |
| `arch.covariance.kernel` | `Substitution` |
| `arch.covariance.var` | `Appender` |
| `arch.unitroot.cointegration` | `CriticalValueWarning` |
| `arch.univariate` | `GeneralizedError` |
| `arch.univariate.recursions` | `ARCHInMeanRecursion`, `EGARCHUpdater`, `EWMAUpdater`, `FIAPARCHUpdater`, `FIGARCHUpdater`, `GARCHUpdater`, `HARCHUpdater`, `MIDASUpdater`, `NGARCHUpdater`, `RiskMetrics2006Updater`, `VolatilityUpdater` |
| `arch.univariate.recursions_python` | `ARCHInMeanRecursion`, `EGARCHUpdater`, `EWMAUpdater`, `FIAPARCHUpdater`, `FIGARCHUpdater`, `GARCHUpdater`, `HARCHUpdater`, `MIDASUpdater`, `NGARCHUpdater`, `RiskMetrics2006Updater` |
| `arch.univariate.volatility` | `BootstrapRng` |
| `arch.utility.array` | `AbstractDocStringInheritor`, `ConcreteClassMeta`, `DocStringInheritor` |
| `arch.utility.exceptions` | `ConvergenceWarning`, `DataScaleWarning`, `InfeasibleTestException`, `InitialValueWarning`, `InvalidLengthWarning`, `StartingValueWarning`, `StudentizationError`, `ValueWarning` |
| `arch.utility.timeseries` | `ColumnNameConflict` |
| `category_encoders.backward_difference` | `Diff` |
| `category_encoders.helmert` | `BaseContrastEncoder`, `ContrastMatrix`, `Helmert` |
| `category_encoders.polynomial` | `Poly` |
| `category_encoders.sum_coding` | `Sum` |
| `category_encoders.utils` | `BaseEncoder`, `EncoderTags`, `EncodingRelation`, `SupervisedTransformerMixin`, `UnsupervisedTransformerMixin` |
| `cvxpy` | `CvxpyDeprecationWarning`, `DCPError`, `DGPError`, `DPPError`, `SolverError` |
| `cvxpy.atoms.quad_form` | `CvxPyDomainError` |
| `cvxpy.cvxcore.python.cvxcore` | `ConstLinOpVector`, `DoubleVector`, `DoubleVector2D`, `IntIntMap`, `IntVector`, `IntVector2D`, `LinOp`, `LinOpVector`, `ProblemData`, `SwigPyIterator` |
| `cvxpy.error` | `DNLPError`, `DQCPError`, `ParameterError` |
| `cvxpy.interface.numpy_interface` | `MatrixInterface`, `NDArrayInterface`, `SparseArrayInterface` |
| `cvxpy.lin_ops` | `LinEqConstr`, `LinLeqConstr`, `LinOp` |
| `cvxpy.lin_ops.backends` | `Constant`, `CooCanonBackend`, `CooTensor`, `CooTensorView`, `RustCanonBackend`, `SciPyCanonBackend`, `SciPyTensorView`, `TensorRepresentation` |
| `cvxpy.lin_ops.lin_utils` | `Counter` |
| `cvxpy.problems.problem` | `Cache` |
| `cvxpy.problems.problem_form` | `ProblemForm` |
| `cvxpy.reductions` | `Chain`, `Complex2Real`, `ConeMatrixStuffing`, `CvxAttr2Constr`, `Dcp2Cone`, `Dgp2Dcp`, `Dqcp2Dcp`, `EvalParams`, `FlipObjective`, `InverseData`, `SolvingChain` |
| `cvxpy.reductions.canonicalization` | `Canonicalization` |
| `cvxpy.reductions.complex2real.complex2real` | `Complex2RealCanonMethods` |
| `cvxpy.reductions.cone2cone.affine2direct` | `Dualize`, `Slacks` |
| `cvxpy.reductions.cone2cone.approx` | `ApproxCone2Cone` |
| `cvxpy.reductions.cone2cone.exact` | `ExactCone2Cone`, `LeafNode`, `NonPosConversion`, `PSDToSvecPSD`, `PowNDConversion`, `SOCConversion`, `SingleVarNode`, `SplitNode` |
| `cvxpy.reductions.cone2cone.extract_direct_cones` | `ExtractDirectCones` |
| `cvxpy.reductions.cone2cone.soc_dim3` | `SOCDim3`, `SOCDim3InverseData`, `SOCTreeData`, `SpecialNode` |
| `cvxpy.reductions.dcp2cone.cone_matrix_stuffing` | `ConeDims`, `DirectCone`, `DirectConeExtras`, `ParamConeProg` |
| `cvxpy.reductions.dgp2dcp.dgp2dcp` | `DgpCanonMethods` |
| `cvxpy.reductions.discrete2mixedint.valinvec2mixedint` | `Valinvec2mixedint` |
| `cvxpy.reductions.dnlp2smooth.dnlp2smooth` | `Dnlp2Smooth` |
| `cvxpy.reductions.dqcp2dcp.dqcp2dcp` | `BisectionData` |
| `cvxpy.reductions.eliminate_pwl.eliminate_pwl` | `EliminatePwl` |
| `cvxpy.reductions.eliminate_zero_sized` | `EliminateZeroSized` |
| `cvxpy.reductions.matrix_stuffing` | `MatrixStuffing` |
| `cvxpy.reductions.solvers.conic_solvers.conic_solver` | `IdentityOperator`, `LinearOperator`, `NegativeIdentityOperator` |
| `cvxpy.reductions.solvers.conic_solvers.knitro_conif` | `CB`, `Ctx`, `Dims` |
| `cvxpy.reductions.solvers.conic_solvers.moreau_conif` | `MoreauSolution` |
| `cvxpy.reductions.solvers.conic_solvers.scip_conif` | `ConstraintTypes`, `VariableTypes` |
| `cvxpy.reductions.solvers.nlp_solvers.diff_engine` | `C_problem` |
| `cvxpy.reductions.solvers.nlp_solvers.nlp_solver` | `Bounds`, `Oracles` |
| `cvxpy.reductions.solvers.solver` | `SolverInverseData` |
| `cvxpy.reductions.solvers.solving_chain` | `ConstantSolver` |
| `cvxpy.reductions.subexpr_cache` | `StructuralKeyCache`, `UncacheableError` |
| `cvxpy.reductions.utilities` | `ReducedMat` |
| `cvxpy.utilities.canonical` | `DefaultDeepCopyContextManager` |
| `cvxpy.utilities.coeff_extractor` | `CoeffExtractor` |
| `cvxpy.utilities.linalg` | `SparseCholeskyMessages` |
| `cvxpy.utilities.psd_utils` | `TriangleKind` |
| `cvxpy.utilities.solver_context` | `SolverInfo` |
| `cvxpy.utilities.versioning` | `Version` |
| `effector` | `Schema` |
| `effector.axis_partitioning` | `Base`, `NoBinningReason` |
| `effector.datasets` | `Base`, `RealDatasetBase` |
| `effector.ingestion` | `ColumnEncoding`, `DataFrameEncoding`, `FeatureMetadata` |
| `effector.method_registry` | `MethodSpec` |
| `effector.models` | `Base` |
| `effector.space_partitioning` | `Base` |
| `effector.theme` | `Theme` |
| `effector.utils` | `AllBinsHaveAtMostOnePointError` |
| `feature_engine.creation.base_creation` | `BaseCreation`, `GetFeatureNamesOutMixin` |
| `feature_engine.creation.cyclical_features` | `BaseNumericalTransformer`, `FitFromDictMixin`, `Substitution` |
| `feature_engine.discretisation.arbitrary` | `BaseDiscretiser` |
| `feature_engine.encoding.ordinal` | `CategoricalInitMixinNA` |
| `feature_engine.encoding.woe` | `CategoricalInitMixin`, `CategoricalMethodsMixin`, `WoE` |
| `feature_engine.imputation.drop_missing_data` | `TransformXyMixin` |
| `feature_engine.imputation.end_tail` | `BaseImputer` |
| `feature_engine.outliers.artbitrary` | `BaseOutlier` |
| `feature_engine.outliers.trimmer` | `WinsorizerBase` |
| `feature_engine.selection.base_recursive_selector` | `BaseRecursiveSelector` |
| `feature_engine.selection.mrmr` | `BaseSelector` |
| `feature_engine.timeseries.forecasting.lag_features` | `BaseForecastTransformer` |
| `hierarchicalforecast.probabilistic_methods` | `CovarianceType` |
| `hierarchicalforecast.utils` | `CodeTimer`, `SMatrix` |
| `lightgbm` | `EarlyStopException` |
| `lightgbm.basic` | `LGBMDeprecationWarning`, `LightGBMError` |
| `linearmodels.iv` | `Interaction` |
| `linearmodels.iv.absorbing` | `Hasher` |
| `linearmodels.panel.model` | `AmbiguityError` |
| `linearmodels.panel.utility` | `AbsorbingEffectError`, `AbsorbingEffectWarning` |
| `linearmodels.shared.exceptions` | `DefaultBandwidthWarning`, `IndexWarning`, `InferenceUnavailableWarning`, `MemoryWarning`, `MissingValueWarning`, `SingletonWarning`, `UnknownOptionError` |
| `linearmodels.shared.hypotheses` | `InapplicableTestStatistic`, `InvalidTestStatistic`, `InvalidTestWarning`, `NormalTestStatistic` |
| `linearmodels.shared.utility` | `AttrDict`, `DataFrameWrapper`, `SeriesWrapper` |
| `mapie.utils` | `NotFittedError` |
| `mlforecast.compat` | `CatBoostRegressor` |
| `mlforecast.distributed.forecast` | `WindowInfo` |
| `mlforecast.grouped_array` | `GroupedArray` |
| `optuna` | `TrialPruned` |
| `optuna.artifacts.exceptions` | `ArtifactNotFound` |
| `optuna.cli` | `CLIUsageError`, `CellValue`, `ExperimentalWarning`, `JournalFileBackend`, `JournalFileStorage`, `JournalRedisBackend`, `JournalRedisStorage`, `JournalStorage`, `RDBStorage`, `TrialState`, `ValueType` |
| `optuna.exceptions` | `DuplicatedStudyError`, `OptunaError`, `StorageInternalError`, `UpdateFinishedTrialError` |
| `optuna.study` | `StudyDirection` |
| `optuna_integration.lightgbm` | `LGBMClassifier`, `LGBMModel`, `LGBMRegressor` |
| `pymoo.config` | `Config` |
| `pymoo.core.algorithm` | `Algorithm`, `Evaluator`, `LoopwiseAlgorithm`, `MetaAlgorithm`, `Termination` |
| `pymoo.core.callback` | `Callback`, `CallbackCollection` |
| `pymoo.core.crossover` | `Crossover` |
| `pymoo.core.decision_making` | `DecisionMaking`, `NeighborFinder` |
| `pymoo.core.decomposition` | `Decomposition` |
| `pymoo.core.duplicate` | `DefaultDuplicateElimination`, `DuplicateElimination`, `HashDuplicateElimination` |
| `pymoo.core.evaluator` | `VoidEvaluator` |
| `pymoo.core.indicator` | `Indicator` |
| `pymoo.core.infill` | `NoDuplicateElimination`, `NoRepair` |
| `pymoo.core.initialization` | `Initialization` |
| `pymoo.core.mating` | `Mating` |
| `pymoo.core.meta` | `Meta` |
| `pymoo.core.mixed` | `Binary`, `Choice`, `ElementwiseDuplicateElimination`, `Individual`, `InfillCriterion`, `Integer`, `MixedVariableDuplicateElimination`, `MixedVariableGA`, `MixedVariableMating`, `MixedVariableSampling`, `Population`, `Problem`, `Real`, `Sampling` |
| `pymoo.core.mutation` | `Mutation` |
| `pymoo.core.problem` | `ElementwiseEvaluationFunction`, `ElementwiseProblem`, `LoopedElementwiseEvaluation` |
| `pymoo.core.recorder` | `DefaultMultiObjectiveRecorder`, `DefaultSingleObjectiveRecorder`, `Recorder` |
| `pymoo.core.repair` | `Operator`, `Repair` |
| `pymoo.core.replacement` | `ImprovementReplacement`, `ReplacementSurvival` |
| `pymoo.core.selection` | `Selection` |
| `pymoo.core.solution` | `Solution`, `SolutionSet` |
| `pymoo.core.survival` | `Survival`, `ToReplacement` |
| `pymoo.core.termination` | `MultipleCriteria`, `NoTermination`, `TerminateIfAll`, `TerminateIfAny` |
| `pymoo.core.variable` | `BoundedVariable`, `Variable` |
| `pymoo.gradient.toolbox.exceptions` | `AxisError`, `ComplexWarning`, `DTypePromotionError`, `ModuleDeprecationWarning`, `RankWarning`, `TooHardError`, `VisibleDeprecationWarning` |
| `pymoo.gradient.toolbox.f2py.auxfuncs` | `F2PYError` |
| `pymoo.gradient.toolbox.f2py.symbolic` | `ArithOp`, `ExprWarning`, `Language`, `Op`, `OpError`, `Precedence`, `RelOp` |
| `pymoo.gradient.toolbox.lib.mixins` | `NDArrayOperatorsMixin` |
| `pymoo.gradient.toolbox.ma` | `MAError`, `MaskError` |
| `pymoo.gradient.toolbox.ma.core` | `MaskedArrayFutureWarning` |
| `pymoo.parallelization` | `DaskParallelization`, `JoblibParallelization`, `RayParallelization`, `StarmapParallelization` |
| `pymoo.vendor.vendor_cmaes` | `MyCMAEvolutionStrategy` |
| `pymoo.vendor.vendor_scipy` | `BFGS`, `CG`, `COBYLA`, `Dogleg`, `LBFGSB`, `NelderMead`, `NewtonCG`, `Optimizer`, `Powell`, `SLSQP`, `TNC`, `TrustConstr`, `TrustExact`, `TrustKrylov`, `TrustNCG` |
| `shap` | `UnsupportedModule` |
| `shap.benchmark` | `ExplanationError` |
| `shap.explainers.pytree` | `ExplainerError` |
| `shap.utils` | `MaskedModel`, `OpChain` |
| `skfolio` | `BaseMeasure`, `BasePortfolio`, `ExtraRiskMeasure`, `PerfMeasure`, `RatioMeasure`, `RiskMeasure` |
| `skfolio.alpha` | `CorrelationMethod`, `ForecastUnit` |
| `skfolio.attribution` | `BaseBreakdown` |
| `skfolio.cluster` | `LinkageMethod` |
| `skfolio.containers` | `BaseField`, `InactivePolicy` |
| `skfolio.distance` | `NBinsMethod` |
| `skfolio.distribution` | `CopulaRotation`, `DependenceMethod`, `SelectionCriterion` |
| `skfolio.exceptions` | `ConvexOptimizationError`, `DuplicateGroupsError`, `EquationToMatrixError`, `FactorNotFoundError`, `GroupNotFoundError`, `NonPositiveVarianceError`, `OptimizationError`, `SkfolioError`, `SolverError` |
| `skfolio.moments` | `GeodesicShrinkageTarget`, `RegimeAdjustmentMethod`, `RegimeAdjustmentTarget`, `ShrunkMuMethods` |
| `skfolio.optimization` | `ObjectiveFunction` |
| `skfolio.utils.stats` | `CSWeighting` |
| `skfolio.utils.tools` | `AutoEnum`, `cached_property_slots` |
| `sklearn.base` | `AttrsDict`, `BaseEstimator`, `BiclusterMixin`, `ClassNamePrefixFeaturesOutMixin`, `ClassifierMixin`, `ClassifierTags`, `ClusterMixin`, `DensityMixin`, `InconsistentVersionWarning`, `MetaEstimatorMixin`, `MultiOutputMixin`, `OneToOneFeatureMixin`, `OutlierMixin`, `ParamsDict`, `RegressorMixin`, `RegressorTags`, `ReprHTMLMixin`, `Tags`, `TargetTags`, `TransformerMixin`, `TransformerTags` |
| `sklearn.calibration` | `HalfBinomialLoss`, `HalfMultinomialLoss`, `HalfMultinomialLossArrayAPI`, `HasMethods`, `MetadataRouter`, `MethodMapping`, `Parallel` |
| `sklearn.callback` | `CallbackSupportMixin` |
| `sklearn.discriminant_analysis` | `DiscriminantAnalysisPredictionMixin`, `LinearClassifierMixin` |
| `sklearn.dummy` | `Interval`, `StrOptions` |
| `sklearn.exceptions` | `ConvergenceWarning`, `DataDimensionalityWarning`, `EfficiencyWarning`, `EstimatorCheckFailedWarning`, `FitFailedWarning`, `NotFittedError`, `PositiveSpectrumWarning`, `SkipTestWarning`, `UndefinedMetricWarning`, `UnsetMetadataPassedError` |
| `sklearn.gaussian_process.kernels` | `GenericKernelMixin`, `NormalizedKernelMixin`, `StationaryKernelMixin` |
| `sklearn.metrics.pairwise` | `ArgKmin`, `MissingValues`, `Options` |
| `sklearn.model_selection` | `BaseShuffleSplit` |
| `sklearn.pipeline` | `Hidden` |
| `sklearn.utils` | `Bunch`, `DataConversionWarning`, `InputTags`, `deprecated` |
| `sklearn.utils.estimator_checks` | `InvalidParameterError`, `NamespaceAndDevice` |
| `sklearn.utils.metadata_routing` | `MetadataRequest` |
| `sklearn.utils.validation` | `FiniteStatus` |
| `sklego.base` | `Clusterer`, `ClustererMeta`, `OutlierModel`, `OutlierModelMeta`, `ProbabilisticClassifier`, `ProbabilisticClassifierMeta` |
| `sklego.common` | `TrainOnlyTransformerMixin` |
| `sklego.meta.grouped_predictor` | `ShrinkageMixin` |
| `sklego.notinstalled` | `NotInstalledPackage` |
| `skore` | `CheckNotApplicable` |
| `skrub.core` | `RejectColumn`, `SingleColumnTransformer` |
| `statsforecast.core` | `GroupedArray`, `ParallelBackend` |
| `statsforecast.utils` | `ArimaMethod`, `Distribution` |
| `statsmodels.base` | `PytestTester` |
| `statsmodels.base.data` | `FormulaicData`, `ModelData`, `PandasData`, `PatsyData`, `cache_readonly`, `cache_writable` |
| `statsmodels.base.model` | `FormulaManager`, `LikelihoodModel`, `Model`, `Optimizer`, `ResultMixin` |
| `statsmodels.base.transform` | `BoxCox` |
| `statsmodels.compat.pandas` | `Appender`, `Substitution` |
| `statsmodels.datasets.utils` | `Dataset` |
| `statsmodels.gam.gam_cross_validation.gam_cross_validation` | `BasePenaltiesPathCV` |
| `statsmodels.gam.generalized_additive_model` | `PenalizedMixin` |
| `statsmodels.iolib.openfile` | `EmptyContextManager` |
| `statsmodels.iolib.table` | `Cell`, `Row` |
| `statsmodels.miscmodels.nonlinls` | `Myfunc` |
| `statsmodels.stats.base` | `Holder`, `LimitedIterationMixin` |
| `statsmodels.tools.docstring` | `Docstring`, `NumpyDocString`, `Parameter`, `ParseError`, `Reader` |
| `statsmodels.tools.grouputils` | `Group`, `GroupSorted`, `Grouping` |
| `statsmodels.tools.parallel` | `ModuleUnavailableWarning` |
| `statsmodels.tools.rootfinding` | `BrentqExpandingInfo` |
| `statsmodels.tools.sm_exceptions` | `CacheWriteWarning`, `CollinearityWarning`, `ConvergenceWarning`, `DomainWarning`, `EstimationWarning`, `HessianInversionWarning`, `HypothesisTestWarning`, `IOWarning`, `InfeasibleTestError`, `InterpolationWarning`, `InvalidTestWarning`, `IterationLimitWarning`, `MissingDataError`, `ModelWarning`, `NotImplementedWarning`, `OutputWarning`, `PerfectSeparationError`, `PerfectSeparationWarning`, `PrecisionWarning`, `SingularMatrixWarning`, `SpecificationWarning`, `ValueWarning`, `X13Error`, `X13NotFoundError`, `X13Warning` |
| `statsmodels.tools.tools` | `Bunch` |
| `statsmodels.tools.transform_model` | `StandardizeTransform` |
| `statsmodels.tools.validation` | `PandasWrapper` |
| `statsmodels.tsa.vector_ar.irf` | `BaseIRAnalysis` |
| `utilsforecast.compat` | `pl_DataFrame`, `pl_Expr`, `pl_Series` |
| `utilsforecast.grouped_array` | `GroupedArray` |
| `utilsforecast.processing` | `DataFrameProcessor`, `ProcessedDF` |
| `xgboost.collective` | `Op` |
| `xgboost.core` | `XGBoostError` |
| `xgboost.libpath` | `XGBoostLibraryNotFound` |
| `xgboost.sklearn` | `TrainingCallback`, `XGBClassifierMixIn`, `XGBRankerMixIn`, `XGBRegressorMixIn` |
