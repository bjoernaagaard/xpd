//! Live rule catalog changes for `subscriptions/listen` (SEP-2575).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rmcp::ErrorData as McpError;
use rmcp::model::SubscriptionFilter;
use rmcp::service::{SubscriptionContext, SubscriptionSendError, SubscriptionSink};
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use super::surfaces::{InputStamp, RULES_URI, collect_rule_inputs};

/// How often an open subscription checks the project's rule files for changes.
const RULE_POLL_INTERVAL: Duration = Duration::from_secs(1);

fn rule_poll_interval() -> Duration {
    std::env::var("XPD_TEST_RULE_POLL_MS")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .map_or(RULE_POLL_INTERVAL, |ms| {
            Duration::from_millis(ms.clamp(10, 1000))
        })
}

/// State that one server connection shares between its subscriptions.
#[derive(Debug, Clone, Default)]
pub(super) struct Subscriptions {
    /// Rule inputs read before the acknowledgment. `rmcp` passes no request ID to
    /// `accepted_subscription_filter`, but awaits it and `listen` in the same task.
    baselines: Arc<Mutex<HashMap<tokio::task::Id, Vec<InputStamp>>>>,
    /// Cancelled at the end of stdin, where `rmcp` waits up to 5 seconds for open requests.
    pub(super) input_closed: CancellationToken,
}

impl Subscriptions {
    /// Returns the part of `requested` that `xpd` serves, and records the state of the rule files
    /// so that a change made as soon as the client reads the acknowledgment is still reported.
    pub(super) fn accept(&self, root: &Path, requested: &SubscriptionFilter) -> SubscriptionFilter {
        let baseline = tokio::task::block_in_place(|| collect_rule_inputs(root));
        if let Some(task) = tokio::task::try_id()
            && let Ok(mut baselines) = self.baselines.lock()
        {
            baselines.insert(task, baseline);
        }
        let mut accepted = SubscriptionFilter::new();
        accepted.resources_list_changed = requested.resources_list_changed;
        accepted.resource_subscriptions = requested.resource_subscriptions.as_ref().map(|uris| {
            uris.iter()
                .filter(|uri| is_rule_uri(uri))
                .cloned()
                .collect()
        });
        accepted
    }

    /// Reports rule changes until the client cancels, disconnects, or closes stdin.
    ///
    /// # Errors
    ///
    /// Returns an error if the rule files cannot be checked or a notification cannot be sent.
    pub(super) async fn serve(
        &self,
        root: &Path,
        context: &SubscriptionContext,
    ) -> Result<(), McpError> {
        let baseline =
            tokio::task::try_id().and_then(|task| self.baselines.lock().ok()?.remove(&task));
        let watches_rules = *context.accepted() != SubscriptionFilter::new();
        tokio::select! {
            () = context.cancelled() => Ok(()),
            () = self.input_closed.cancelled() => Ok(()),
            result = report_changes(root, baseline, context.sink()), if watches_rules => result,
        }
    }
}

/// Accepts the shape and not the name, because a later edit can add the named package or rule.
fn is_rule_uri(uri: &str) -> bool {
    let Some(rest) = uri.strip_prefix(RULES_URI) else {
        return false;
    };
    let Some(path) = rest.strip_prefix('/') else {
        return rest.is_empty();
    };
    path.split('/').count() <= 2 && path.split('/').all(|segment| !segment.is_empty())
}

async fn report_changes(
    root: &Path,
    mut known: Option<Vec<InputStamp>>,
    sink: &SubscriptionSink,
) -> Result<(), McpError> {
    let mut ticks = tokio::time::interval(rule_poll_interval());
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        let root = root.to_path_buf();
        let current = tokio::task::spawn_blocking(move || collect_rule_inputs(&root))
            .await
            .map_err(|err| McpError::internal_error(err.to_string(), None))?;
        if known.as_ref() == Some(&current) {
            continue;
        }
        known = Some(current);
        notify_catalog_changed(sink)
            .await
            .map_err(|err| McpError::internal_error(err.to_string(), None))?;
    }
}

async fn notify_catalog_changed(sink: &SubscriptionSink) -> Result<(), SubscriptionSendError> {
    if sink.accepted().resources_list_changed == Some(true) {
        sink.notify_resource_list_changed().await?;
    }
    for uri in sink.accepted().resource_subscriptions.iter().flatten() {
        sink.notify_resource_updated(uri).await?;
    }
    Ok(())
}
