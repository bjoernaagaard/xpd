# Match linearmodels imports and preserve fix inputs

Status. Accepted.

`from-linearmodels` verifies the import for names that can also come from another library, including `OLS` and `IV2SLS`. A second import of the same name makes the binding uncertain. Ast-grep orders global utilities by matches outside `has` and `inside`, so `lm-fit` uses a standalone `lm-model` utility to establish the dependency.

`formula-power-term` applies its replacement twice. The first match consumes the separator after the term, so a second pass reaches adjacent terms skipped by the first. The pack declares no aliases because its fixes use names already in the source. It declares no package checks because Formulaic and PyHDFE ship as linearmodels dependencies, and the optional xxhash cache did not consistently save time.

Consequences. The `absorb-not-categorical` finding has no fix because a continuous absorbed variable can be intentional. The `removed-in-linearmodels` finding for `linearmodels.utility` has no fix because its public names moved to several modules. The `deprecated-in-linearmodels` finding for `DROP_MISSING` has no fix because uses of the name can extend beyond the matched occurrence.

Evidence. See `rules/linearmodels/pack.yml`, `rules/linearmodels/utils/from-linearmodels.yml`, `rules/linearmodels/utils/lm-fit.yml`, `rules/linearmodels/formula-power-term.yml`, `rules/linearmodels/absorb-not-categorical.yml`, `rules/linearmodels/removed-in-linearmodels.yml` and `rules/linearmodels/deprecated-in-linearmodels.yml`.
