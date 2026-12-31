# Codex CLI model selection in 0.0.1412

A Windows ordinary unregistered chat test on 2026-12-31 returned `agent_runtime_failed`. The visible provider also changed during the test. Anonymized Shell diagnostics for the test session confirmed three Core restart requests, three Codex model selections and twelve commands dropped after changes of session epoch. A source review found an unconditional Core restart in the Codex model-selection callback and a possible API-option substitution while CLI status was not yet available. The correspondence of every individual restart or provider change with a particular user action is not proven.

The candidate changes model selection to a correlated live IPC update, retains the ordinary chat's explicit provider and model, and avoids silent fallback. Local verification is source-only; the repaired behavior requires successful CI and a subsequent installed Windows test.
