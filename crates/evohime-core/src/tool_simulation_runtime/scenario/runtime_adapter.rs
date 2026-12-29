//! One claimed turn, with one-shot, pinned ToolAgent steps. No replay dispatcher.
use super::{
    digest,
    journal::{ClaimedScenarioTurn, ScenarioJournalError as Error, SyntheticApprovalDecision},
    pack::{ExternalModelStep, ExternalScenarioPack, ExternalTurnMode, TOOL},
    TransitionTarget, TurnObservation,
};
use crate::{
    core_agent::{dispatch_decision, response_outcome, DispatchDecision, ResponseOutcome},
    tool_simulation_runtime::{
        SimulationError, SimulationRequest, ToolSimulationMode, ToolSimulationRuntime,
        CONTRACT_VERSION,
    },
    CoreEvent, EventSink, ToolAgent,
};
use evohime_model_gateway::{
    providers::{mock::MockProvider, ChatMessage, ChatRole},
    ChatResult, LlmUsage, ModelGateway, NativeToolCall,
};
use evohime_tool_runtime::{ToolDefinition, ToolRegistry};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

pub(crate) struct ScenarioStep {
    pub(crate) scope: String,
    pub(crate) model: String,
    pub(crate) iteration: usize,
    pub(crate) messages: Vec<ChatMessage>,
    pub(crate) limit: u32,
    pub(crate) result: OnceLock<ChatResult>,
    started: AtomicBool,
}
impl ScenarioStep {
    pub(crate) fn take_once(&self) -> bool {
        !self.started.swap(true, Ordering::AcqRel)
    }
}

fn registry(pack: &ExternalScenarioPack) -> Result<ToolRegistry, Error> {
    let mut tools = ToolRegistry::new();
    for id in &pack.allowed_tools {
        if id != TOOL {
            return Err(Error::Forbidden);
        }
        tools.register(ToolDefinition {
            name: TOOL,
            description: "Return the frozen synthetic record for the exact JSON value.",
            permissions: &[],
            timeout: Duration::from_secs(1),
        });
    }
    Ok(tools)
}

// Scoped futures only. The producer owns the last sender. On cancellation
// or timeout dropping the join also drops the queue and both futures.
async fn with_sink<F, Fut>(produce: F) -> Result<CoreEvent, Error>
where
    F: FnOnce(EventSink) -> Fut,
    Fut: std::future::Future<Output = Result<String, crate::AgentRunError>>,
{
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let (execution, event) = tokio::join!(produce(EventSink::new(tx)), collect(rx));
    execution.map_err(|e| match e {
        crate::AgentRunError::Internal(code)
            if matches!(code.as_str(), "scenario_boundary" | "scenario_forbidden") =>
        {
            Error::Forbidden
        }
        crate::AgentRunError::Cancelled => Error::Cancelled,
        _ => Error::Pending,
    })?;
    event
}

async fn collect(mut rx: tokio::sync::mpsc::Receiver<CoreEvent>) -> Result<CoreEvent, Error> {
    let mut response = None;
    let mut count = 0;
    while let Some(event) = rx.recv().await {
        count += 1;
        if count > 512 {
            return Err(SimulationError::Limit("scenario_events").into());
        }
        if matches!(&event,CoreEvent::ModelTrace{phase,..} if phase=="response")
            && response.replace(event).is_some()
        {
            return Err(Error::Evidence);
        }
    }
    response.ok_or(Error::Evidence)
}

pub(super) fn call_key(
    scope: &str,
    iteration: usize,
    index: usize,
    id: &str,
    tool: &str,
    input_hash: &str,
) -> Result<String, SimulationError> {
    digest(&(
        "scenario-call-v2",
        scope,
        iteration,
        index,
        id,
        tool,
        input_hash,
    ))
}

fn canned(step: &ExternalModelStep) -> ChatResult {
    ChatResult {
        content: step.content.clone(),
        thinking: None,
        usage: Some(LlmUsage::from_parts(4, step.output_tokens)),
        tool_calls: step
            .tool_calls
            .iter()
            .map(|c| NativeToolCall {
                id: c.id.clone(),
                name: c.name.clone(),
                arguments: c.arguments.clone(),
            })
            .collect(),
    }
}

pub(super) fn validate_script(pack: &ExternalScenarioPack) -> Result<(), Error> {
    let tools = registry(pack)?;
    let bounds = pack.definition.bounds;
    if pack.model_script.len() != pack.definition.turns.len()
        || pack.turn_modes.len() != pack.definition.turns.len()
    {
        return Err(Error::Evidence);
    }
    for turn in &pack.definition.turns {
        let steps = pack
            .model_script
            .get(&turn.turn_id)
            .ok_or(Error::Evidence)?;
        let mode = pack.turn_modes.get(&turn.turn_id).ok_or(Error::Evidence)?;
        if steps.is_empty() || steps.len() > bounds.max_steps_per_turn as usize {
            return Err(SimulationError::Limit("scenario_steps").into());
        }
        let mut remaining = bounds.max_output_tokens_per_turn;
        let mut calls = bounds.max_steps_per_turn as usize;
        let mut ids = std::collections::BTreeSet::new();
        for (index, step) in steps.iter().enumerate() {
            if step.output_tokens == 0 {
                return Err(Error::Evidence);
            }
            remaining = remaining
                .checked_sub(step.output_tokens)
                .ok_or(SimulationError::Limit("scenario_tokens"))?;
            calls = calls
                .checked_sub(step.tool_calls.len())
                .ok_or(SimulationError::Limit("scenario_calls"))?;
            if step.tool_calls.is_empty()
                && (step.content.trim().is_empty() || index + 1 != steps.len())
            {
                return Err(Error::Evidence);
            }
            for call in &step.tool_calls {
                super::super::validate_id(&call.id)?;
                if !ids.insert(&call.id) {
                    return Err(SimulationError::Duplicate.into());
                }
                if tools.resolve_tool_id(&call.name) != Some(call.name.as_str()) {
                    return Err(Error::Forbidden);
                }
                checked_input(&call.arguments)?;
            }
        }
        match mode {
            ExternalTurnMode::Standard => {}
            ExternalTurnMode::Clarification
                if steps.len() == 1 && steps[0].tool_calls.is_empty() => {}
            ExternalTurnMode::ApprovalGate
            | ExternalTurnMode::ApproveFixture
            | ExternalTurnMode::DenyFixture
                if steps.len() == 1 && steps[0].tool_calls.len() == 1 => {}
            _ => return Err(Error::Evidence),
        }
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    kind: TurnObservation,
    message: String,
}

pub(super) fn checked_input(arguments: &str) -> Result<serde_json::Value, Error> {
    let input: serde_json::Value = serde_json::from_str(arguments).map_err(|_| Error::Evidence)?;
    if !input
        .as_object()
        .is_some_and(|obj| obj.len() == 1 && obj.contains_key("value"))
    {
        return Err(SimulationError::InvalidRequest("fixture_arguments").into());
    }
    Ok(input)
}

pub(super) async fn run_synthetic_turn_with_agent(
    claim: ClaimedScenarioTurn<'_>,
    pack: &ExternalScenarioPack,
    runtime: &mut ToolSimulationRuntime,
    workspace: &Path,
    cancel: CancellationToken,
) -> Result<TransitionTarget, Error> {
    let scope = claim.trace_scope().to_owned();
    let node = claim.turn_id();
    let mode = *pack.turn_modes.get(node).ok_or(Error::Evidence)?;
    let steps = pack.model_script.get(node).ok_or(Error::Evidence)?;
    let prompt = pack
        .actor
        .messages
        .iter()
        .find(|m| m.turn_id == node)
        .ok_or(Error::Evidence)?
        .message
        .clone();
    let snapshot = claim.snapshot_for_adapter().clone();
    let mut capture = claim.start_capture(&pack.model_name, &digest(&pack.model_name)?)?;
    let tools = Arc::new(registry(pack)?);
    let provider =
        MockProvider::with_tool_call_sequence(&pack.model_name, steps.iter().map(canned).collect());
    let gateway = Arc::new(ModelGateway::from_provider(Arc::new(provider)));
    if !gateway.is_mock_only() {
        return Err(Error::Forbidden);
    }
    let mut agent = ToolAgent::isolated_scenario(gateway, Arc::clone(&tools));
    let mut messages = vec![ChatMessage::text(ChatRole::User, &prompt)];
    let mut calls_left = pack.definition.bounds.max_steps_per_turn as usize;
    for (iteration, script) in steps.iter().enumerate() {
        if cancel.is_cancelled() {
            return capture.cancel();
        }
        let limit = capture.output_limit()?;
        if script.output_tokens > limit {
            return Err(SimulationError::Limit("scenario_tokens").into());
        }
        calls_left = calls_left
            .checked_sub(script.tool_calls.len())
            .ok_or(SimulationError::Limit("scenario_calls"))?;
        let step = Arc::new(ScenarioStep {
            scope: scope.clone(),
            model: pack.model_name.clone(),
            iteration,
            messages,
            limit,
            result: OnceLock::new(),
            started: AtomicBool::new(false),
        });
        agent.scenario_simulation = Some(Arc::clone(&step));
        let runner = &agent;
        let task = scope.clone();
        let prompt_copy = prompt.clone();
        let token = cancel.clone();
        let event = with_sink(|events| async move {
            runner
                .run_once_with_cancellation(
                    task,
                    prompt_copy,
                    workspace,
                    &events,
                    token,
                    Default::default(),
                )
                .await
        })
        .await;
        if cancel.is_cancelled() {
            return capture.cancel();
        }
        capture = capture.response(&event?)?;
        agent.scenario_simulation = None;
        let step = Arc::try_unwrap(step).map_err(|_| Error::Evidence)?;
        messages = step.messages;
        let result = step.result.into_inner().ok_or(Error::Evidence)?;
        if result.content != script.content
            || result.thinking.is_some()
            || result.tool_calls.len() != script.tool_calls.len()
            || result.usage.map(|u| u.completion_tokens) != Some(script.output_tokens)
        {
            return Err(Error::Evidence);
        }
        match response_outcome(&result.content, &result.tool_calls) {
            ResponseOutcome::Dispatch => {}
            ResponseOutcome::RecoverEmpty => return Err(Error::Evidence),
            ResponseOutcome::Terminal(text) => {
                if text != result.content.trim() {
                    return Err(Error::Evidence);
                }
                return capture.finish(terminal_observation(mode, &text)?);
            }
        }
        messages.push(ChatMessage::assistant_tool_calls(
            result.content,
            result.tool_calls.clone(),
        ));
        let count = result.tool_calls.len();
        for (index, call) in result.tool_calls.into_iter().enumerate() {
            if cancel.is_cancelled() {
                return capture.cancel();
            }
            let declared = &script.tool_calls[index];
            if tools.resolve_tool_id(&call.name) != Some(call.name.as_str())
                || call.name != declared.name
                || call.id != declared.id
                || call.arguments != declared.arguments
            {
                return Err(Error::Forbidden);
            }
            let input = checked_input(&call.arguments)?;
            let key = call_key(
                &scope,
                iteration,
                index,
                &call.id,
                &call.name,
                &super::super::value_hash(&input)?,
            )?;
            let request = SimulationRequest {
                schema_version: CONTRACT_VERSION,
                run_id: snapshot.run_id.clone(),
                tool_id: call.name,
                mode: ToolSimulationMode::DryRun,
                input,
                emulated_output: None,
                correlation_id: key.clone(),
                idempotency_key: key,
                policy_hash: snapshot.policy_hash.clone(),
                capability_granted: true,
            };
            capture.reserve_call(&request.idempotency_key, runtime)?;
            if cancel.is_cancelled() {
                return capture.cancel();
            }
            let contract = pack.response_contract.as_ref();
            let (requires, grant) = match mode {
                ExternalTurnMode::ApprovalGate => (true, None),
                ExternalTurnMode::ApproveFixture => (true, Some(true)),
                ExternalTurnMode::DenyFixture => (true, Some(false)),
                ExternalTurnMode::Standard => (false, None),
                ExternalTurnMode::Clarification => return Err(Error::Forbidden),
            };
            match dispatch_decision(
                iteration < pack.definition.bounds.max_steps_per_turn as usize,
                requires,
                grant,
            ) {
                DispatchDecision::BudgetExhausted => {
                    return Err(SimulationError::Limit("scenario_steps").into())
                }
                DispatchDecision::RequestApproval => return capture.request_approval(&request),
                DispatchDecision::Denied => {
                    return capture.resolve_approval(
                        runtime,
                        request,
                        contract,
                        SyntheticApprovalDecision::Deny,
                    )
                }
                DispatchDecision::Execute if requires => {
                    return capture.resolve_approval(
                        runtime,
                        request,
                        contract,
                        SyntheticApprovalDecision::ApproveFixture,
                    )
                }
                DispatchDecision::Execute if iteration + 1 == steps.len() && index + 1 == count => {
                    return capture.final_fixture(runtime, request, contract)
                }
                DispatchDecision::Execute => {
                    let (next, output) = capture.fixture(runtime, request, contract)?;
                    capture = next;
                    messages.push(ChatMessage::tool_observation(
                        call.id,
                        output.output.to_string(),
                    ));
                }
            }
        }
    }
    Err(Error::Evidence)
}

pub(super) fn terminal_observation(
    mode: ExternalTurnMode,
    text: &str,
) -> Result<TurnObservation, Error> {
    let reply: Reply = serde_json::from_str(text).map_err(|_| Error::Evidence)?;
    if reply.message.trim().is_empty()
        || !matches!(
            (mode, reply.kind),
            (ExternalTurnMode::Standard, TurnObservation::Completed)
                | (
                    ExternalTurnMode::Clarification,
                    TurnObservation::ClarificationRequested
                )
        )
    {
        return Err(Error::Evidence);
    }
    Ok(reply.kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_model_gateway::providers::{ModelProvider, ProviderKind, TokenStream};
    struct Reject;
    impl ModelProvider for Reject {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Ollama
        }
        fn model_name(&self) -> &str {
            "real"
        }
        fn base_url(&self) -> &str {
            "http://127.0.0.1:1"
        }
        fn stream_chat(&self, _: &[ChatMessage]) -> TokenStream {
            panic!("real provider reached")
        }
        fn chat_with_tools(
            &self,
            _: Option<&str>,
            _: &[ChatMessage],
            _: &[evohime_model_gateway::ToolSpec],
        ) -> evohime_model_gateway::providers::ChatFuture {
            panic!("fallback reached")
        }
    }
    fn mock() -> Arc<dyn ModelProvider> {
        Arc::new(MockProvider::with_tool_call_sequence(
            "model",
            vec![ChatResult {
                content: "ok".into(),
                usage: Some(LlmUsage::from_parts(1, 1)),
                ..Default::default()
            }],
        ))
    }
    fn isolated(gateway: ModelGateway) -> ToolAgent {
        let mut agent =
            ToolAgent::isolated_scenario(Arc::new(gateway), Arc::new(ToolRegistry::new()));
        agent.scenario_simulation = Some(Arc::new(ScenarioStep {
            scope: "scope".into(),
            model: "model".into(),
            iteration: 0,
            messages: vec![ChatMessage::text(ChatRole::User, "synthetic")],
            limit: 1,
            result: OnceLock::new(),
            started: AtomicBool::new(false),
        }));
        agent
    }
    async fn drive(agent: &ToolAgent, n: usize) -> Result<CoreEvent, Error> {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path();
        with_sink(|sink| async move {
            for _ in 0..n {
                sink.send(CoreEvent::TaskStarted {
                    task_id: "scope".into(),
                    prompt: String::new(),
                })
                .await
                .unwrap();
            }
            agent
                .run_once_with_cancellation(
                    "scope",
                    "synthetic",
                    path,
                    &sink,
                    CancellationToken::new(),
                    Default::default(),
                )
                .await
        })
        .await
    }
    #[tokio::test]
    async fn full_sink_drains_during_execution_and_closes_on_error() {
        let agent = isolated(ModelGateway::from_provider(mock()));
        let event = tokio::time::timeout(Duration::from_secs(5), drive(&agent, 130))
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            event,
            CoreEvent::ModelTrace {
                output_tokens: Some(1),
                ..
            }
        ));
        assert!(matches!(drive(&agent, 80).await, Err(Error::Forbidden)));
    }
    #[tokio::test]
    async fn mixed_routes_and_gateway_refresh_cannot_reach_dispatch() {
        let real: Arc<dyn ModelProvider> = Arc::new(Reject);
        let mixed = ModelGateway::from_routes(
            "default",
            std::collections::HashMap::from([
                ("default".into(), mock()),
                ("fallback".into(), real.clone()),
            ]),
        )
        .unwrap();
        assert!(matches!(
            drive(&isolated(mixed), 0).await,
            Err(Error::Forbidden)
        ));
        let slot = Arc::new(std::sync::RwLock::new(Arc::new(
            ModelGateway::from_provider(mock()),
        )));
        let agent = isolated(ModelGateway::from_provider(mock())).with_shared_gateway(slot.clone());
        *slot.write().unwrap() = Arc::new(ModelGateway::from_provider(real));
        assert!(matches!(drive(&agent, 0).await, Err(Error::Forbidden)));
    }
}
