//! Frozen acceptance benchmark for private-symbol indexing and code-retrieval clone discovery
//! (Slices 1-4). Must-pair concept copies must outrank syntactically similar negative controls
//! (Mahalanobis distance, sandwich covariance, and graph Laplacian smoothness penalty).

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

const CLONE_FIXTURE_FILES: &[(&str, &str)] = &[
    (
        "pkg/__init__.py",
        "\"\"\"Fixture package mirroring scikit-power calculation homes.\"\"\"\n",
    ),
    (
        "pkg/portfolio/__init__.py",
        "from pkg.portfolio.construction import portfolio_variance\n\
         __all__ = [\"portfolio_variance\"]\n",
    ),
    (
        "pkg/portfolio/construction.py",
        "import numpy as np\n\n\
         def portfolio_variance(weights, covariance) -> float:\n\
         \x20   \"\"\"Portfolio return variance ``w^T Sigma w``.\"\"\"\n\
         \x20   w = np.asarray(weights, dtype=np.float64)\n\
         \x20   sigma = np.asarray(covariance, dtype=np.float64)\n\
         \x20   return (w @ sigma @ w).item()\n",
    ),
    (
        "pkg/coupling/chance_fbmc.py",
        "import numpy as np\n\n\
         def total_error_std(cov) -> float:\n\
         \x20   \"\"\"Aggregate forecast-error standard deviation ``sqrt(1^T Sigma 1)``.\"\"\"\n\
         \x20   c = np.asarray(cov, dtype=np.float64)\n\
         \x20   ones = np.ones(c.shape[0], dtype=np.float64)\n\
         \x20   return np.sqrt(ones @ c @ ones).item()\n",
    ),
    (
        "pkg/forecasting/weighting.py",
        "import numpy as np\n\n\
         def equal_weight_forecast_variance(covariance) -> float:\n\
         \x20   \"\"\"Equal-weight combination forecast error variance ``w^T Sigma w``.\"\"\"\n\
         \x20   cov = np.asarray(covariance, dtype=np.float64)\n\
         \x20   k = cov.shape[0]\n\
         \x20   equal_w = np.full(k, 1.0 / k, dtype=np.float64)\n\
         \x20   return (equal_w @ cov @ equal_w).item()\n",
    ),
    (
        "pkg/nonparametric/sandwich.py",
        "import numpy as np\n\n\
         def linear_prediction_se(eval_design, cov):\n\
         \x20   \"\"\"Compute pointwise standard errors sqrt(e_i' V e_i) for rows of ``eval_design``.\"\"\"\n\
         \x20   var = np.sum((eval_design @ cov) * eval_design, axis=1)\n\
         \x20   return np.asarray(np.sqrt(np.maximum(var, 0.0)), dtype=np.float64)\n",
    ),
    (
        "pkg/nonparametric/local_polynomial.py",
        "import numpy as np\n\n\
         def _projection_leverage(design, inverse):\n\
         \x20   \"\"\"Return the diagonal of the local weighted least-squares smoother hat matrix.\"\"\"\n\
         \x20   return np.einsum(\"ij,ji->i\", design, inverse)\n",
    ),
    (
        "pkg/nonparametric/bandwidth.py",
        "import numpy as np\n\n\
         def bandwidth_smoother_leverage(design, inverse):\n\
         \x20   \"\"\"Hat-matrix diagonal leverage used during local bandwidth selection.\"\"\"\n\
         \x20   return np.einsum(\"ij,ji->i\", design, inverse)\n",
    ),
    (
        "pkg/derivatives/interconnector.py",
        "import numpy as np\n\n\
         def interconnector_level_error(design, covariance):\n\
         \x20   \"\"\"Pointwise standard error of the fitted spread level across periods.\"\"\"\n\
         \x20   return np.sqrt(np.sum((design @ covariance) * design, axis=1).clip(min=0.0))\n",
    ),
    (
        "pkg/curves/error_covariance.py",
        "import numpy as np\n\n\
         def contrast_variance_denominator(contrasts, variance):\n\
         \x20   \"\"\"Row-wise quadratic variance denominator for linear Wald contrasts.\"\"\"\n\
         \x20   return np.sum((contrasts @ variance) * contrasts, axis=1)\n",
    ),
    (
        "pkg/seasonality/decomposition.py",
        "import numpy as np\n\n\
         def regression_hat_diagonal(top_dense, inv_gram):\n\
         \x20   \"\"\"Diagonal of the regression smoother hat matrix ``diag(X G^-1 X^T)``.\"\"\"\n\
         \x20   return np.sum((top_dense @ inv_gram) * top_dense, axis=1)\n",
    ),
    (
        "pkg/metrics/distances.py",
        "import numpy as np\n\n\
         def mahalanobis_distance(point, mean, inv_cov) -> float:\n\
         \x20   \"\"\"Multivariate Mahalanobis distance ``sqrt((x - mu)^T Sigma^-1 (x - mu))``.\"\"\"\n\
         \x20   diff = np.asarray(point, dtype=np.float64) - np.asarray(mean, dtype=np.float64)\n\
         \x20   return float(np.sqrt(diff @ inv_cov @ diff))\n",
    ),
    (
        "pkg/stats/covariance.py",
        "import numpy as np\n\n\
         def sandwich_covariance(bread, meat):\n\
         \x20   \"\"\"Huber-White matrix sandwich covariance estimator ``B M B``.\"\"\"\n\
         \x20   return bread @ meat @ bread\n",
    ),
    (
        "pkg/graph/spectral.py",
        "import numpy as np\n\n\
         def laplacian_smoothness_penalty(signal, laplacian) -> float:\n\
         \x20   \"\"\"Graph signal Dirichlet smoothness energy ``f^T L f``.\"\"\"\n\
         \x20   f = np.asarray(signal, dtype=np.float64)\n\
         \x20   return float(f @ laplacian @ f)\n",
    ),
];

const NEGATIVE_CONTROLS: &[&str] = &[
    "pkg.metrics.distances.mahalanobis_distance",
    "pkg.stats.covariance.sandwich_covariance",
    "pkg.graph.spectral.laplacian_smoothness_penalty",
];

fn xpd_bin() -> &'static str {
    env!("CARGO_BIN_EXE_xpd")
}

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for &(rel, content) in files {
        let dest = root.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).expect("create fixture parent dir");
        }
        fs::write(&dest, content).expect("write fixture file");
    }
}

fn run_xpd(cwd: &Path, args: &[&str]) -> Value {
    let out = Command::new(xpd_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn xpd");
    assert!(
        out.status.success(),
        "xpd {:?} failed (status={:?}):\nstdout: {}\nstderr: {}",
        args,
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    serde_json::from_slice(&out.stdout).expect("valid JSON output from xpd")
}

fn symbol_names(report: &Value) -> Vec<String> {
    report["symbols"]
        .as_array()
        .expect("symbols array in find output")
        .iter()
        .filter_map(|entry| entry["name"].as_str().map(ToOwned::to_owned))
        .collect()
}

fn rank_of(names: &[String], target: &str) -> Option<usize> {
    names.iter().position(|name| name == target)
}

fn assert_outranks_negatives(label: &str, names: &[String], expected_any: &[&str]) {
    let best_expected = expected_any
        .iter()
        .filter_map(|candidate| rank_of(names, candidate).map(|pos| (pos, *candidate)))
        .min_by_key(|(pos, _)| *pos);
    let Some((best_pos, matched_name)) = best_expected else {
        panic!(
            "{label}: none of expected homes {expected_any:?} appeared in ranked symbols {names:?}"
        );
    };
    for negative in NEGATIVE_CONTROLS {
        if let Some(neg_pos) = rank_of(names, negative) {
            assert!(
                best_pos < neg_pos,
                "{label}: expected {matched_name} (rank {best_pos}) to outrank negative {negative} (rank {neg_pos}); full ranking={names:?}",
            );
        }
    }
}

struct McpSession {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    reader: BufReader<ChildStdout>,
    next_id: u64,
}

impl McpSession {
    fn start(root: &Path) -> Self {
        let mut child = Command::new(xpd_bin())
            .args(["mcp", "--root", root.to_str().expect("utf8 root")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn xpd mcp");

        let mut stdin = child.stdin.take().expect("mcp stdin");
        let stdout = child.stdout.take().expect("mcp stdout");
        let mut reader = BufReader::new(stdout);

        let init = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "clone-test", "version": "1.0"}
            }
        });
        writeln!(stdin, "{init}").expect("write mcp initialize");
        stdin.flush().expect("flush mcp initialize");

        let mut line = String::new();
        let mut initialized_ok = false;
        while reader.read_line(&mut line).expect("read mcp init line") > 0 {
            if let Ok(parsed) = serde_json::from_str::<Value>(&line)
                && parsed.get("id") == Some(&json!(1))
            {
                initialized_ok = true;
                break;
            }
            line.clear();
        }
        assert!(initialized_ok, "no MCP initialize response");

        let initialized = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        });
        writeln!(stdin, "{initialized}").expect("write mcp initialized");
        stdin.flush().expect("flush mcp initialized");

        Self {
            child: Some(child),
            stdin: Some(stdin),
            reader,
            next_id: 2,
        }
    }

    fn call(&mut self, tool_name: &str, arguments: &Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments
            }
        });
        let stdin = self.stdin.as_mut().expect("mcp stdin open");
        writeln!(stdin, "{request}").expect("write mcp jsonrpc");
        stdin.flush().expect("flush mcp stdin");

        let mut line = String::new();
        let mut found = None;
        while self.reader.read_line(&mut line).expect("read mcp line") > 0 {
            if let Ok(parsed) = serde_json::from_str::<Value>(&line)
                && parsed.get("id") == Some(&json!(id))
            {
                found = Some(parsed);
                break;
            }
            line.clear();
        }
        let response = found.unwrap_or_else(|| panic!("no MCP response for {tool_name} (id={id})"));
        assert!(
            response.get("error").is_none(),
            "MCP tool {tool_name} returned protocol error: {response}"
        );
        assert_ne!(
            response["result"].get("isError").and_then(Value::as_bool),
            Some(true),
            "MCP tool {tool_name} returned tool error: {response}"
        );
        response["result"]["structuredContent"].clone()
    }

    fn close(mut self) {
        drop(self.stdin.take());
        if let Some(mut child) = self.child.take() {
            let _ = child.wait();
        }
    }
}

impl Drop for McpSession {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn verify_slice2_and_slice3(root: &Path, session: &mut McpSession) {
    write_files(root, CLONE_FIXTURE_FILES);
    let summary = session.call(
        "index",
        &json!({
            "target": "pkg",
            "package": "pkg",
            "write_vectors": true
        }),
    );
    assert!(
        summary["entries"].as_u64().unwrap_or(0) >= 12,
        "expected private and public definitions in local index, got {summary}"
    );
    assert!(
        summary["code_vectors"].as_str().is_some(),
        "expected code_vectors sidecar path in index summary, got {summary}"
    );

    let found = session.call(
        "find",
        &json!({
            "query": "diagonal of the hat matrix leverage",
            "package": "pkg",
            "limit": 8
        }),
    );
    let names = symbol_names(&found);
    let rank = rank_of(
        &names,
        "pkg.nonparametric.local_polynomial._projection_leverage",
    );
    assert!(
        rank.is_some_and(|pos| pos < 3),
        "expected _projection_leverage in top 3 for hat-matrix query, got {names:?}"
    );

    let code_cases: &[(&str, &str, &[&str])] = &[
        (
            "variance-equal-weight",
            "equal_w = np.full(k, 1.0 / k, dtype=np.float64)\nreturn (equal_w @ cov @ equal_w).item()",
            &["pkg.portfolio.construction.portfolio_variance"],
        ),
        (
            "variance-total-error-std",
            "c = np.asarray(cov, dtype=np.float64)\nones = np.ones(c.shape[0], dtype=np.float64)\nreturn np.sqrt(ones @ c @ ones).item()",
            &[
                "pkg.portfolio.construction.portfolio_variance",
                "pkg.forecasting.weighting.equal_weight_forecast_variance",
            ],
        ),
        (
            "row-wise-prediction-se",
            "level_error = np.sqrt(np.sum((design @ covariance) * design, axis=1).clip(min=0.0))",
            &["pkg.nonparametric.sandwich.linear_prediction_se"],
        ),
        (
            "hat-matrix-einsum",
            "leverage = np.einsum(\"ij,ji->i\", design, inverse)",
            &["pkg.nonparametric.local_polynomial._projection_leverage"],
        ),
        (
            "hat-matrix-type4",
            "hat_diag = np.sum((top_dense @ inv_gram) * top_dense, axis=1)",
            &[
                "pkg.nonparametric.local_polynomial._projection_leverage",
                "pkg.nonparametric.bandwidth.bandwidth_smoother_leverage",
                "pkg.nonparametric.sandwich.linear_prediction_se",
            ],
        ),
    ];

    for (label, snippet, expected_homes) in code_cases {
        let found = session.call(
            "find",
            &json!({
                "code": snippet,
                "package": "pkg",
                "limit": 12
            }),
        );
        let names = symbol_names(&found);
        assert_outranks_negatives(label, &names, expected_homes);
    }
}

fn verify_slice4(root: &Path, out_str: &str, session: &mut McpSession) {
    let similar = run_xpd(
        root,
        &[
            "find",
            "--similar-to",
            "pkg.coupling.chance_fbmc.total_error_std",
            "--package",
            "pkg",
            "--index",
            out_str,
            "--limit",
            "12",
            "--format",
            "json",
        ],
    );
    let sim_names = symbol_names(&similar);
    assert!(
        !sim_names
            .iter()
            .any(|name| name == "pkg.coupling.chance_fbmc.total_error_std"),
        "expected --similar-to to exclude the query symbol itself, got {sim_names:?}"
    );
    assert_outranks_negatives(
        "similar-to-total-error-std",
        &sim_names,
        &[
            "pkg.portfolio.construction.portfolio_variance",
            "pkg.forecasting.weighting.equal_weight_forecast_variance",
        ],
    );

    let mcp_found = session.call(
        "find",
        &json!({
            "code": "level_error = np.sqrt(np.sum((design @ covariance) * design, axis=1).clip(min=0.0))",
            "package": "pkg",
            "limit": 12
        }),
    );
    let mcp_names = symbol_names(&mcp_found);
    assert_outranks_negatives(
        "mcp-code-find",
        &mcp_names,
        &["pkg.nonparametric.sandwich.linear_prediction_se"],
    );

    let mcp_similar = session.call(
        "find",
        &json!({
            "similar_to": "pkg.nonparametric.bandwidth.bandwidth_smoother_leverage",
            "package": "pkg",
            "limit": 12
        }),
    );
    let mcp_sim_names = symbol_names(&mcp_similar);
    assert!(
        !mcp_sim_names
            .iter()
            .any(|name| name == "pkg.nonparametric.bandwidth.bandwidth_smoother_leverage"),
        "expected MCP similar_to to exclude itself, got {mcp_sim_names:?}"
    );
    assert_outranks_negatives(
        "mcp-similar-to-leverage",
        &mcp_sim_names,
        &["pkg.nonparametric.local_polynomial._projection_leverage"],
    );
}

fn verify_slice5(root: &Path, out_str: &str, session: &mut McpSession) {
    let cli_dups = run_xpd(
        root,
        &[
            "find",
            "--duplicates",
            "--package",
            "pkg",
            "--index",
            out_str,
            "--min-similarity",
            "0.5",
            "--limit",
            "25",
            "--format",
            "json",
        ],
    );
    let pairs = cli_dups["pairs"]
        .as_array()
        .expect("CLI --duplicates must return a pairs array");
    assert!(
        !pairs.is_empty(),
        "expected at least one duplicate pair above 0.5, got {cli_dups}"
    );
    let mut prev_sim = f64::INFINITY;
    for pair in pairs {
        let left = pair["left"]["name"].as_str().expect("left symbol name");
        let right = pair["right"]["name"].as_str().expect("right symbol name");
        let sim = pair["similarity"].as_f64().expect("numeric similarity");
        assert_ne!(
            left, right,
            "duplicate pair must not pair a symbol with itself"
        );
        assert!(
            left < right,
            "duplicate pair must be canonically ordered: {left} vs {right}"
        );
        assert!(
            sim <= prev_sim + 1e-6,
            "duplicate pairs must be sorted descending: {sim} after {prev_sim}"
        );
        prev_sim = sim;
    }
    let has_leverage_pair = pairs.iter().any(|pair| {
        let left = pair["left"]["name"].as_str().unwrap_or("");
        let right = pair["right"]["name"].as_str().unwrap_or("");
        left == "pkg.nonparametric.bandwidth.bandwidth_smoother_leverage"
            && right == "pkg.nonparametric.local_polynomial._projection_leverage"
    });
    assert!(
        has_leverage_pair,
        "expected leverage clone pair in CLI --duplicates output, got {cli_dups}"
    );

    let pair_key = |pair: &Value| {
        (
            pair["left"]["name"].as_str().unwrap_or("").to_owned(),
            pair["right"]["name"].as_str().unwrap_or("").to_owned(),
        )
    };
    let unpaged = run_xpd(
        root,
        &[
            "find",
            "--duplicates",
            "--package",
            "pkg",
            "--index",
            out_str,
            "--min-similarity",
            "0.5",
            "--limit",
            "100000",
            "--format",
            "json",
        ],
    );
    let full: Vec<(String, String)> = unpaged["pairs"]
        .as_array()
        .expect("unpaged pairs")
        .iter()
        .map(pair_key)
        .collect();
    assert_eq!(unpaged["truncated"].as_bool(), Some(false), "{unpaged}");
    assert_eq!(cli_dups["total"].as_u64(), Some(full.len() as u64));
    assert_eq!(
        cli_dups["truncated"].as_bool(),
        Some(full.len() > pairs.len()),
        "a page shorter than the total must report truncated"
    );

    let mut paged = Vec::new();
    let mut offset = 0_u64;
    loop {
        let offset_arg = offset.to_string();
        let page = run_xpd(
            root,
            &[
                "find",
                "--duplicates",
                "--package",
                "pkg",
                "--index",
                out_str,
                "--min-similarity",
                "0.5",
                "--limit",
                "7",
                "--offset",
                &offset_arg,
                "--format",
                "json",
            ],
        );
        paged.extend(
            page["pairs"]
                .as_array()
                .expect("page pairs")
                .iter()
                .map(pair_key),
        );
        if let Some(next) = page["next_offset"].as_u64() {
            assert_eq!(page["truncated"].as_bool(), Some(true), "{page}");
            offset = next;
        } else {
            assert_eq!(page["truncated"].as_bool(), Some(false), "{page}");
            break;
        }
    }
    assert_eq!(
        paged, full,
        "pages joined by next_offset must equal the full ranking"
    );

    let module = "pkg.nonparametric.bandwidth";
    let under = |name: &str| name == module || name.starts_with(&format!("{module}."));
    let filtered = run_xpd(
        root,
        &[
            "find",
            "--duplicates",
            "--package",
            "pkg",
            "--index",
            out_str,
            "--min-similarity",
            "0.5",
            "--limit",
            "25",
            "--module",
            module,
            "--format",
            "json",
        ],
    );
    let kept: Vec<(String, String)> = filtered["pairs"]
        .as_array()
        .expect("filtered pairs")
        .iter()
        .map(pair_key)
        .collect();
    let expected: Vec<(String, String)> = full
        .iter()
        .filter(|(l, r)| under(l) || under(r))
        .cloned()
        .collect();
    assert!(
        !kept.is_empty(),
        "module filter must keep the leverage pair: {filtered}"
    );
    assert_eq!(
        kept, expected,
        "--module keeps exactly the pairs with a side under it"
    );
    let sibling = run_xpd(
        root,
        &[
            "find",
            "--duplicates",
            "--package",
            "pkg",
            "--index",
            out_str,
            "--min-similarity",
            "0.5",
            "--module",
            "pkg.nonparametric.band",
            "--format",
            "json",
        ],
    );
    assert_eq!(
        sibling["total"].as_u64(),
        Some(0),
        "a module prefix matches whole segments only: {sibling}"
    );

    let mcp_dups = session.call(
        "find",
        &json!({
            "duplicates": "cross-module",
            "package": "pkg",
            "min_similarity": 0.5,
            "limit": 25
        }),
    );
    assert_eq!(
        mcp_dups["mode"].as_str(),
        Some("duplicates"),
        "expected MCP find duplicates mode, got {mcp_dups}"
    );
    let mcp_pairs = mcp_dups["pairs"]
        .as_array()
        .expect("MCP duplicates must return a pairs array");
    assert!(
        !mcp_pairs.is_empty(),
        "expected cross-module duplicate pairs, got {mcp_dups}"
    );
    for pair in mcp_pairs {
        let left = pair["left"]["name"].as_str().expect("left symbol name");
        let right = pair["right"]["name"].as_str().expect("right symbol name");
        assert_ne!(
            left.rsplit_once('.').map(|(m, _)| m),
            right.rsplit_once('.').map(|(m, _)| m),
            "cross-module mode must exclude same-module pairs: {left} vs {right}"
        );
    }
    let mcp_has_leverage_pair = mcp_pairs.iter().any(|pair| {
        let left = pair["left"]["name"].as_str().unwrap_or("");
        let right = pair["right"]["name"].as_str().unwrap_or("");
        left == "pkg.nonparametric.bandwidth.bandwidth_smoother_leverage"
            && right == "pkg.nonparametric.local_polynomial._projection_leverage"
    });
    assert!(
        mcp_has_leverage_pair,
        "expected leverage clone pair in MCP cross-module duplicates, got {mcp_dups}"
    );

    let mcp_page = session.call(
        "find",
        &json!({
            "duplicates": "all",
            "package": "pkg",
            "min_similarity": 0.5,
            "modules": ["pkg.nonparametric"],
            "limit": 1
        }),
    );
    let mcp_total = mcp_page["total"].as_u64().expect("MCP duplicates total");
    assert_eq!(
        mcp_page["truncated"].as_bool(),
        Some(mcp_total > 1),
        "{mcp_page}"
    );
    assert_eq!(
        mcp_page["next_offset"].as_u64(),
        (mcp_total > 1).then_some(1),
        "{mcp_page}"
    );
}

/// Two call-sequence clones from the scikit-com sweep (dynd/xpd#120): the Dawid–Sebastiani
/// score (`np.cov` → `slogdet` → `solve`) and a Gaussian log-likelihood (`slogdet` + `solve` +
/// `einsum`), each written twice with different surrounding code. Three statistics functions
/// share only common calls (`asarray`, `mean`, `std`) and must gain nothing from them.
const CALL_CLONE_FIXTURE_FILES: &[(&str, &str)] = &[
    (
        "calls/__init__.py",
        "\"\"\"Call-sequence clone fixture.\"\"\"\n",
    ),
    (
        "calls/intraday/ensemble.py",
        "import math\n\nimport numpy as np\n\n\
         def dawid_sebastiani_ensemble(observation, ensemble) -> float:\n\
         \x20   \"\"\"Multivariate Dawid-Sebastiani score of an ensemble.\"\"\"\n\
         \x20   obs = np.asarray(observation, dtype=np.float64)\n\
         \x20   ens = np.asarray(ensemble, dtype=np.float64)\n\
         \x20   mu = np.mean(ens, axis=0)\n\
         \x20   cov = np.cov(ens, rowvar=False, ddof=1)\n\
         \x20   if cov.ndim == 0:\n\
         \x20       return float(math.log(cov) + ((float(obs) - float(mu)) ** 2) / cov)\n\
         \x20   sign, logdet = np.linalg.slogdet(cov)\n\
         \x20   if sign <= 0.0:\n\
         \x20       raise ValueError(\"ensemble sample covariance must be positive definite\")\n\
         \x20   diff = obs - mu\n\
         \x20   return float(logdet + diff @ np.linalg.solve(cov, diff))\n",
    ),
    (
        "calls/risk/scoring.py",
        "import numpy as np\n\n\
         def dawid_sebastiani_score(y_true, scenarios) -> float:\n\
         \x20   \"\"\"The Dawid-Sebastiani score of scenarios.\"\"\"\n\
         \x20   members = np.asarray(scenarios, dtype=np.float64)\n\
         \x20   gap = np.asarray(y_true, dtype=np.float64) - members.mean(axis=0)\n\
         \x20   covariance = np.atleast_2d(np.cov(members, rowvar=False))\n\
         \x20   _, log_det = np.linalg.slogdet(covariance)\n\
         \x20   return (gap @ np.linalg.solve(covariance, gap)).item() + log_det.item()\n",
    ),
    (
        "calls/derivatives/bid_based.py",
        "import numpy as np\n\n\
         def innovation_log_likelihood(innovations, covariances) -> float:\n\
         \x20   \"\"\"Gaussian log-likelihood of filter innovations.\"\"\"\n\
         \x20   y = np.asarray(innovations, dtype=np.float64)\n\
         \x20   n = np.asarray(covariances, dtype=np.float64)\n\
         \x20   _, log_det = np.linalg.slogdet(n)\n\
         \x20   quadratic = np.einsum(\"ti,ti->t\", y, np.linalg.solve(n, y[..., None])[..., 0])\n\
         \x20   return -0.5 * float(np.sum(quadratic + log_det))\n",
    ),
    (
        "calls/portfolio/covariance.py",
        "import math\n\nimport numpy as np\n\n\
         def gaussian_log_likelihood(returns, covariance):\n\
         \x20   \"\"\"Gaussian log-likelihood of each period's returns under its covariance.\"\"\"\n\
         \x20   values = np.atleast_2d(np.asarray(returns, dtype=np.float64))\n\
         \x20   matrices = np.asarray(covariance, dtype=np.float64).reshape(\n\
         \x20       values.shape[0], values.shape[1], -1\n\
         \x20   )\n\
         \x20   _, log_det = np.linalg.slogdet(matrices)\n\
         \x20   solved = np.linalg.solve(matrices, values[..., None])[..., 0]\n\
         \x20   quadratic = np.einsum(\"ti,ti->t\", values, solved)\n\
         \x20   return 0.5 * (-values.shape[1] * math.log(2.0 * math.pi) - log_det - quadratic)\n",
    ),
    (
        "calls/bidding/arbitrage.py",
        "import numpy as np\n\n\
         def spread_sharpe_ratio(spreads) -> float:\n\
         \x20   \"\"\"Sharpe ratio of spread returns.\"\"\"\n\
         \x20   x = np.asarray(spreads, dtype=np.float64)\n\
         \x20   return float(np.mean(x) / np.std(x, ddof=1))\n",
    ),
    (
        "calls/bidding/virtual.py",
        "import numpy as np\n\n\
         def virtual_portfolio_sharpe(profits) -> float:\n\
         \x20   \"\"\"Sharpe ratio of virtual bid profits.\"\"\"\n\
         \x20   p = np.asarray(profits, dtype=np.float64)\n\
         \x20   return float(np.mean(p) / np.std(p))\n",
    ),
    (
        "calls/metrics/standardize.py",
        "import numpy as np\n\n\
         def standardized_scores(values):\n\
         \x20   \"\"\"Z-scores of values.\"\"\"\n\
         \x20   v = np.asarray(values, dtype=np.float64)\n\
         \x20   return (v - np.mean(v)) / np.std(v)\n",
    ),
];

fn index_package_via_mcp(
    root: &Path,
    session: &mut McpSession,
    files: &[(&str, &str)],
    package: &str,
) {
    write_files(root, files);
    let summary = session.call(
        "index",
        &json!({
            "target": package,
            "package": package,
            "write_vectors": true
        }),
    );
    assert!(
        summary["code_vectors"].as_str().is_some(),
        "expected code_vectors for {package}, got {summary}"
    );
}

fn package_pairs(root: &Path, index: &str, package: &str, min_similarity: &str) -> Vec<Value> {
    let page = run_xpd(
        root,
        &[
            "find",
            "--duplicates",
            "--package",
            package,
            "--index",
            index,
            "--min-similarity",
            min_similarity,
            "--limit",
            "100000",
            "--format",
            "json",
        ],
    );
    page["pairs"].as_array().expect("pairs array").clone()
}

fn duplicate_pairs(root: &Path, index: &str) -> Vec<Value> {
    package_pairs(root, index, "calls", "0.3")
}

/// Each indexed entry by name, from the sidecar `<package>.json`.
fn sidecar_entries(index: &str, package: &str) -> std::collections::HashMap<String, Value> {
    let sidecar: Value = serde_json::from_str(
        &fs::read_to_string(Path::new(index).join(format!("{package}.json")))
            .expect("read sidecar"),
    )
    .expect("sidecar JSON");
    sidecar["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|entry| {
            (
                entry["name"].as_str().expect("name").to_owned(),
                entry.clone(),
            )
        })
        .collect()
}

fn pair_names(pair: &Value) -> (String, String) {
    (
        pair["left"]["name"].as_str().expect("left").to_owned(),
        pair["right"]["name"].as_str().expect("right").to_owned(),
    )
}

fn verify_slice6(root: &Path, index: &str, session: &mut McpSession) {
    index_package_via_mcp(root, session, CALL_CLONE_FIXTURE_FILES, "calls");

    let sidecar_path = Path::new(index).join("calls.json");
    let mut sidecar: Value =
        serde_json::from_str(&fs::read_to_string(&sidecar_path).expect("read sidecar"))
            .expect("sidecar JSON");
    let calls_of: std::collections::HashMap<String, Vec<String>> = sidecar["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|entry| {
            let calls = entry["calls"].as_array().map_or_else(Vec::new, |calls| {
                calls
                    .iter()
                    .filter_map(|c| c.as_str().map(ToOwned::to_owned))
                    .collect()
            });
            (entry["name"].as_str().expect("name").to_owned(), calls)
        })
        .collect();
    assert_eq!(
        calls_of["calls.risk.scoring.dawid_sebastiani_score"],
        [
            "numpy.asarray",
            "numpy.atleast_2d",
            "numpy.cov",
            "numpy.linalg.slogdet",
            "numpy.linalg.solve"
        ],
        "index records resolved NumPy calls in source order, without method calls"
    );
    for entry in sidecar["entries"].as_array_mut().expect("entries") {
        entry.as_object_mut().expect("entry object").remove("calls");
    }
    let plain_dir = root.join("sidecar_written_before_calls");
    fs::create_dir_all(&plain_dir).expect("plain dir");
    for file in fs::read_dir(index).expect("index dir") {
        let file = file.expect("index file").path();
        let file_name = file.file_name().expect("name");
        if file_name.to_string_lossy().starts_with("calls.") {
            fs::copy(&file, plain_dir.join(file_name)).expect("copy");
        }
    }
    fs::write(plain_dir.join("calls.json"), sidecar.to_string()).expect("write plain sidecar");

    let lifted = duplicate_pairs(root, index);
    let plain = duplicate_pairs(root, plain_dir.to_str().expect("utf8"));
    let plain_score: std::collections::HashMap<(String, String), f64> = plain
        .iter()
        .map(|pair| {
            assert!(
                pair.get("code_similarity").is_none(),
                "no calls, no lift: {pair}"
            );
            (
                pair_names(pair),
                pair["similarity"].as_f64().expect("similarity"),
            )
        })
        .collect();

    for pair in &lifted {
        let key = pair_names(pair);
        let score = pair["similarity"].as_f64().expect("similarity");
        let cosine = plain_score
            .get(&key)
            .copied()
            .unwrap_or_else(|| panic!("every pair is also a plain pair at 0.3: {pair}"));
        match pair["code_similarity"].as_f64() {
            None => assert!(
                (score - cosine).abs() < 1e-6,
                "an unlifted pair keeps its cosine: {pair} vs {cosine}"
            ),
            Some(code) => {
                assert!(
                    (code - cosine).abs() < 1e-6,
                    "code_similarity is the cosine: {pair}"
                );
                assert!(
                    code >= 0.75 - 1e-6,
                    "call evidence needs a cosine floor: {pair}"
                );
                assert!(
                    score >= code && score <= code + 0.6 * (1.0 - code) + 1e-6,
                    "a lift closes at most 60% of the gap to 1: {pair}"
                );
                let shared: Vec<&str> = pair["shared_calls"]
                    .as_array()
                    .expect("shared_calls with a lift")
                    .iter()
                    .filter_map(Value::as_str)
                    .collect();
                assert!(shared.len() >= 3, "a lift needs three shared calls: {pair}");
                for call in shared {
                    assert!(
                        calls_of[&key.0].iter().any(|c| c == call)
                            && calls_of[&key.1].iter().any(|c| c == call),
                        "{call} is a call of both sides: {pair}"
                    );
                }
            }
        }
    }
    assert_eq!(
        lifted.len(),
        plain.len(),
        "at a 0.3 threshold call evidence reorders pairs but adds none"
    );

    let find = |a: &str, b: &str| {
        lifted
            .iter()
            .position(|pair| pair_names(pair) == (a.to_owned(), b.to_owned()))
            .unwrap_or_else(|| panic!("pair {a} <> {b} missing from {lifted:?}"))
    };
    let dawid = find(
        "calls.intraday.ensemble.dawid_sebastiani_ensemble",
        "calls.risk.scoring.dawid_sebastiani_score",
    );
    let likelihood = find(
        "calls.derivatives.bid_based.innovation_log_likelihood",
        "calls.portfolio.covariance.gaussian_log_likelihood",
    );
    let sharpe = find(
        "calls.bidding.arbitrage.spread_sharpe_ratio",
        "calls.bidding.virtual.virtual_portfolio_sharpe",
    );
    for clone in [dawid, likelihood] {
        assert!(
            lifted[clone]["code_similarity"].is_number(),
            "a rare shared call triad lifts the clone: {}",
            lifted[clone]
        );
    }
    assert!(
        lifted[sharpe].get("code_similarity").is_none(),
        "common calls alone never lift a pair: {}",
        lifted[sharpe]
    );
}

/// Algebraically equal clones from the scikit-com sweep (dynd/xpd#126): the hedged generator
/// profit written expanded and as net cover, with one control per false-positive guard.
const ALGEBRA_FIXTURE_FILES: &[(&str, &str)] = &[
    (
        "algebra/__init__.py",
        "\"\"\"Algebraic clone fixture.\"\"\"\n",
    ),
    (
        "algebra/structural/contract_bidding.py",
        r#"import numpy as np


def hedged_variable_profit(price, residual_demand, marginal_cost, contract_price, contract_quantity):
    """Generator period variable profit ``DR(p)*(p - MC) - (p - PC)*QC``."""
    p = np.asarray(price, dtype=np.float64)
    dr = np.asarray(residual_demand, dtype=np.float64)
    return dr * (p - marginal_cost) - (p - contract_price) * contract_quantity


def hedged_profit_net_cover(price, residual_demand, marginal_cost, contract_price, contract_quantity):
    """Equivalent profit ``(DR(p) - QC)*(p - MC) + (PC - MC)*QC``."""
    p = np.asarray(price, dtype=np.float64)
    dr = np.asarray(residual_demand, dtype=np.float64)
    return (dr - contract_quantity) * (p - marginal_cost) + (
        contract_price - marginal_cost
    ) * contract_quantity


def hedged_profit_labelled(price, residual_demand, marginal_cost, contract_price, contract_quantity, label):
    """Generator period variable profit ``DR(p)*(p - MC) - (p - PC)*QC`` for a labelled unit."""
    p = np.asarray(price, dtype=np.float64)
    dr = np.asarray(residual_demand, dtype=np.float64)
    return dr * (p - marginal_cost) - (p - contract_price) * contract_quantity


def hedged_profit_hourly_sum(p, dr, mc, qc):
    """Variable profit over seven weighted hours ``sum_k k*(DR - QC)*(p - MC)``."""
    return (
        1 * (dr - qc) * (p - mc) + 2 * (dr - qc) * (p - mc) + 3 * (dr - qc) * (p - mc)
        + 4 * (dr - qc) * (p - mc) + 5 * (dr - qc) * (p - mc) + 6 * (dr - qc) * (p - mc)
        + 7 * (dr - qc) * (p - mc)
    )


def hedged_profit_hourly_total(p, dr, mc, qc):
    """Variable profit over seven weighted hours ``28*(DR - QC)*(p - MC)``."""
    return 28 * (dr - qc) * (p - mc)
"#,
    ),
    (
        "algebra/structural/_helpers.py",
        r#"import numpy as np


def _hedged_variable_profit(price, residual_demand, marginal_cost, contract_price, contract_quantity):
    """Generator period variable profit ``DR(p)*(p - MC) - (p - PC)*QC``."""
    p = np.asarray(price, dtype=np.float64)
    dr = np.asarray(residual_demand, dtype=np.float64)
    return dr * (p - marginal_cost) - (p - contract_price) * contract_quantity


def _hedged_profit_net_cover(price, residual_demand, marginal_cost, contract_price, contract_quantity):
    """Equivalent profit ``(DR(p) - QC)*(p - MC) + (PC - MC)*QC``."""
    p = np.asarray(price, dtype=np.float64)
    dr = np.asarray(residual_demand, dtype=np.float64)
    return (dr - contract_quantity) * (p - marginal_cost) + (
        contract_price - marginal_cost
    ) * contract_quantity
"#,
    ),
];

fn verify_slice7(root: &Path, index: &str, session: &mut McpSession) {
    index_package_via_mcp(root, session, ALGEBRA_FIXTURE_FILES, "algebra");
    let entries = sidecar_entries(index, "algebra");
    let contract = "algebra.structural.contract_bidding";
    let helpers = "algebra.structural._helpers";
    assert_eq!(
        entries[&format!("{contract}.hedged_variable_profit")]["return_expression"],
        "(+ (* $1 (+ $0 (- $2))) (- (* $4 (+ $0 (- $3)))))",
        "index records the normalized return over parameter positions, coercions stripped"
    );
    assert!(
        entries[&format!("{contract}.hedged_profit_hourly_sum")]
            .get("return_expression")
            .is_none(),
        "an expression above the size cap is not recorded"
    );
    for control in [
        "hedged_profit_hourly_total",
        "hedged_profit_labelled",
        "hedged_profit_net_cover",
    ] {
        assert!(
            entries[&format!("{contract}.{control}")]["return_expression"].is_string(),
            "{control} records a return expression, so its row tests only its guard"
        );
    }
    assert!(
        entries[&format!("{helpers}._hedged_profit_net_cover")]["return_expression"].is_string(),
        "private functions record return expressions too"
    );

    let pairs = package_pairs(root, index, "algebra", "0.3");
    let pair = |a: &str, b: &str| {
        pairs
            .iter()
            .find(|pair| pair_names(pair) == (a.to_owned(), b.to_owned()))
            .cloned()
    };
    let rows = [
        (
            "equal hedged profit",
            format!("{contract}.hedged_profit_net_cover"),
            format!("{contract}.hedged_variable_profit"),
            true,
        ),
        (
            "parameter count differs",
            format!("{contract}.hedged_profit_labelled"),
            format!("{contract}.hedged_profit_net_cover"),
            false,
        ),
        (
            "above the size cap",
            format!("{contract}.hedged_profit_hourly_sum"),
            format!("{contract}.hedged_profit_hourly_total"),
            false,
        ),
        (
            "both sides private",
            format!("{helpers}._hedged_profit_net_cover"),
            format!("{helpers}._hedged_variable_profit"),
            false,
        ),
    ];
    for (row, left, right, lifted) in rows {
        let found = pair(&left, &right);
        let equal = found
            .as_ref()
            .is_some_and(|p| p["equal_return"].as_bool() == Some(true));
        assert_eq!(equal, lifted, "{row}: {found:?}");
        if lifted {
            let found = found.expect("lifted pair");
            let code = found["code_similarity"].as_f64().expect("code_similarity");
            let score = found["similarity"].as_f64().expect("similarity");
            assert!(
                code >= 0.75 - 1e-6,
                "{row}: equal returns need the cosine floor"
            );
            assert!(
                (score - (code + 0.6 * (1.0 - code))).abs() < 1e-4 && score > 0.85,
                "{row}: equal returns close 60% of the gap to 1: {found}"
            );
        }
    }
}

/// Hamilton-filter and Kim-smoother copies from the scikit-com sweep (dynd/xpd#127): three
/// smoothers written as `xi.sum(axis=1)`, `pairwise *= ...` and a normalized `@` inside a class
/// method, the forward filters next to them, and a backward induction from a terminal payoff.
const RECURSION_FIXTURE_FILES: &[(&str, &str)] = &[
    (
        "recur/__init__.py",
        "\"\"\"Recursion clone fixture.\"\"\"\n",
    ),
    (
        "recur/balancing/regime_switching.py",
        r#"import numpy as np


def filter_balancing_prices(emission, transitions, initial):
    """Return the marginal log likelihood and normalized log state probabilities."""
    predicted = np.empty_like(emission)
    filtered = np.empty_like(emission)
    scales = np.empty(len(emission))
    predicted[0] = np.log(initial)
    for t, density in enumerate(emission):
        if t:
            joint = filtered[t - 1, :, None] + transitions[t - 1]
            predicted[t] = np.logaddexp(joint[0], joint[1])
        left, right = predicted[t] + density
        scales[t] = np.logaddexp(left, right)
        filtered[t] = left - scales[t], right - scales[t]
    return float(scales.sum()), predicted, filtered


def smooth_balancing_prices(predicted, filtered, transitions):
    """Recover smoothed probabilities and adjacent state pairs from log filter output."""
    backward = np.exp(filtered[:-1, :, None] + transitions - predicted[1:, None, :])
    xi = np.empty_like(backward)
    smoothed = np.empty_like(filtered)
    smoothed[-1] = np.exp(filtered[-1])
    for k in reversed(range(len(xi))):
        xi[k] = backward[k] * smoothed[k + 1]
        smoothed[k] = xi[k].sum(axis=1)
    return smoothed, xi
"#,
    ),
    (
        "recur/forecasting/regime_distribution.py",
        r#"import numpy as np
from scipy.special import log_softmax


def forward_probabilities(density, transition, initial):
    """Normalize log probabilities after each emission to retain extreme observations."""
    prior = np.log(initial)
    filtered = np.empty_like(density)
    increments = np.empty(len(density))
    for t, emission in enumerate(density):
        if t:
            prior = np.logaddexp.reduce(filtered[t - 1, :, None] + transition[t - 1])
        joint = prior + emission
        normalizer = np.logaddexp.reduce(joint)
        increments[t] = normalizer
        filtered[t] = joint - normalizer
    return float(increments.sum()), filtered, transition


def regime_posterior(density, transition, initial):
    """Combine the forward filter with the backward recursion for smoothed probabilities."""
    likelihood, filtered, transition = forward_probabilities(density, transition, initial)
    smoothed = np.empty_like(filtered)
    smoothed[-1] = np.exp(filtered[-1])
    pairwise = np.exp(log_softmax(filtered[:-1, :, None] + transition, axis=1))
    for t in reversed(range(len(density) - 1)):
        pairwise[t] *= smoothed[t + 1]
        smoothed[t] = pairwise[t].sum(axis=1)
    return likelihood, np.exp(filtered), smoothed, pairwise
"#,
    ),
    (
        "recur/derivatives/spike_regime_spot.py",
        r#"import numpy as np


def filter_regimes(prices, transition, prior):
    """Accumulate log evidence and filtered probabilities of the base and spike regimes."""
    filtered = np.empty((prices.size, 2))
    evidence = np.empty_like(prices)
    other = 1 - prior
    for t, price in enumerate(prices):
        a, b = np.log(prior) - price**2, np.log(other) - abs(price)
        evidence[t] = np.logaddexp(a, b)
        f, g = np.exp(a - evidence[t]), np.exp(b - evidence[t])
        filtered[t] = f, g
        prior, other = f * transition[0][0] + g * transition[1][0], f * transition[0][1] + g * transition[1][1]
    return evidence.sum(), filtered


class SpikeRegimeParameters:
    """Base and spike regime parameters with a filter and a smoother."""

    def __init__(self, transition, prior):
        self.transition = transition
        self.prior = prior

    def infer(self, prices):
        """Filter and smooth one price series, starting at the presample base."""
        likelihood, filtered = filter_regimes(prices, self.transition, self.prior)
        reverse = filtered[:-1, :, None] * np.asarray(self.transition)
        reverse /= reverse.sum(axis=1, keepdims=True)
        smoothed = np.empty_like(filtered)
        smoothed[-1] = filtered[-1]
        for t in range(len(prices) - 2, -1, -1):
            row = reverse[t] @ smoothed[t + 1]
            smoothed[t] = row / row.sum()
        pairwise = reverse * smoothed[1:, None, :]
        return likelihood, filtered, smoothed, pairwise
"#,
    ),
    (
        "recur/derivatives/exercise.py",
        r#"import numpy as np


def option_values(payoff, transition, discount):
    """Backward induction of discounted option values on a Markov price grid."""
    values = np.empty((len(transition) + 1, payoff.size))
    values[-1] = payoff
    for t in reversed(range(len(transition))):
        values[t] = np.maximum(payoff, discount * transition[t] @ values[t + 1])
    return values
"#,
    ),
];

fn verify_slice8(root: &Path, index: &str, session: &mut McpSession) {
    index_package_via_mcp(root, session, RECURSION_FIXTURE_FILES, "recur");
    let entries = sidecar_entries(index, "recur");
    let smoother = "backward:t+1:seed[-1]<-[-1]:reduce(last)";
    let rows: [(&str, &str, &[&str]); 7] = [
        (
            "smoother via xi.sum(axis=1)",
            "recur.balancing.regime_switching.smooth_balancing_prices",
            &[smoother],
        ),
        (
            "smoother via pairwise *=",
            "recur.forecasting.regime_distribution.regime_posterior",
            &[smoother],
        ),
        (
            "smoother via @ in a method",
            "recur.derivatives.spike_regime_spot.SpikeRegimeParameters",
            &[smoother],
        ),
        (
            "forward filter, elementwise logaddexp",
            "recur.balancing.regime_switching.filter_balancing_prices",
            &[],
        ),
        (
            "forward filter, logaddexp.reduce",
            "recur.forecasting.regime_distribution.forward_probabilities",
            &["forward:t-1:reduce(first)"],
        ),
        (
            "forward filter, carried scalars",
            "recur.derivatives.spike_regime_spot.filter_regimes",
            &[],
        ),
        (
            "backward induction from a payoff",
            "recur.derivatives.exercise.option_values",
            &["backward:t+1:seed[-1]:reduce(last)"],
        ),
    ];
    for (row, symbol, expected) in rows {
        let tags: Vec<&str> = entries[symbol]
            .get("recursions")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |tags| {
                tags.iter().filter_map(Value::as_str).collect()
            });
        assert_eq!(tags, expected, "{row}: {symbol}");
    }

    let pairs = package_pairs(root, index, "recur", "0.85");
    let smoothers = [
        "recur.balancing.regime_switching.smooth_balancing_prices",
        "recur.derivatives.spike_regime_spot.SpikeRegimeParameters",
        "recur.forecasting.regime_distribution.regime_posterior",
    ];
    for (at, left) in smoothers.iter().enumerate() {
        for right in &smoothers[at + 1..] {
            let found = pairs
                .iter()
                .find(|pair| pair_names(pair) == ((*left).to_owned(), (*right).to_owned()))
                .unwrap_or_else(|| panic!("smoothers {left} <> {right} pair: {pairs:?}"));
            assert_eq!(
                found["shared_recursions"],
                json!([smoother]),
                "the smoother tag lifts the pair: {found}"
            );
        }
    }
    for pair in &pairs {
        let (left, right) = pair_names(pair);
        let lifted_filter = pair.get("shared_recursions").is_some()
            && [&left, &right]
                .iter()
                .any(|name| name.contains("filter") || name.contains("forward"));
        assert!(
            !lifted_filter,
            "forward filters never take the smoother lift: {pair}"
        );
    }
}

fn run_with_session(check: impl FnOnce(&Path, &str, &mut McpSession)) {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    let out = root.join(".xpd/indexes");
    let out_str = out.to_str().expect("utf8 out").to_owned();
    let mut session = McpSession::start(root);
    check(root, &out_str, &mut session);
    session.close();
}

#[test]
fn clone_discovery_pkg_slices_2_to_5() {
    run_with_session(|root, out_str, session| {
        verify_slice2_and_slice3(root, session);
        verify_slice4(root, out_str, session);
        verify_slice5(root, out_str, session);
    });
}

#[test]
fn clone_discovery_calls_slice_6() {
    run_with_session(verify_slice6);
}

#[test]
fn clone_discovery_algebra_slice_7() {
    run_with_session(verify_slice7);
}

#[test]
fn clone_discovery_recursion_slice_8() {
    run_with_session(verify_slice8);
}
