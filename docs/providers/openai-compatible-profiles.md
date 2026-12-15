# OpenAI-compatible provider profiles

`openai_compatible` is the shared chat transport. In provider settings every
vendor is a separate entry in one provider list: OpenAI, OpenRouter, Groq,
Google Gemini, Mistral, Cloudflare Workers AI, NVIDIA NIM, Cerebras, Hugging
Face Inference Providers, DeepSeek, xAI, Together AI, Fireworks AI, Moonshot
(Kimi), Z.AI (GLM), SambaNova, Nebius Token Factory, Rout, AnyModel and UnoRouter. Picking a vendor sets
its OpenAI-compatible profile internally: the profile identifies the vendor
independently from the transport. Fixed profiles use their trusted base URL;
only the `custom` entry accepts a user-supplied HTTPS or loopback URL.

| Profile | Base URL |
| --- | --- |
| OpenAI | `https://api.openai.com/v1` |
| OpenRouter | `https://openrouter.ai/api/v1` |
| Groq | `https://api.groq.com/openai/v1` |
| Google Gemini | `https://generativelanguage.googleapis.com/v1beta/openai` |
| Mistral | `https://api.mistral.ai/v1` |
| Cloudflare Workers AI | Built from the account ID; see below |
| NVIDIA NIM | `https://integrate.api.nvidia.com/v1` |
| Cerebras | `https://api.cerebras.ai/v1` |
| Hugging Face Inference Providers | `https://router.huggingface.co/v1` |
| DeepSeek | `https://api.deepseek.com/v1` |
| xAI (Grok) | `https://api.x.ai/v1` |
| Together AI | `https://api.together.ai/v1` |
| Fireworks AI | `https://api.fireworks.ai/inference/v1` |
| Moonshot (Kimi) | `https://api.moonshot.ai/v1` |
| Z.AI (GLM) | `https://api.z.ai/api/paas/v4` |
| SambaNova | `https://api.sambanova.ai/v1` |
| Nebius Token Factory | `https://api.tokenfactory.nebius.com/v1` |
| Rout | `https://api.rout.my/v1` |
| AnyModel | `https://anymodel.org/v1` |
| UnoRouter | `https://api.unorouter.com/v1` |

Core tool ids are provider-safe by construction: `read`,
`git_status`. The declared function name is sent unchanged, so a returned
tool call needs no reverse mapping and the same spelling appears in the prompt,
the request, the receipts, and the logs. Only Core-owned metadata such as the
manifest hash is stripped from the request.

Durable records written before the rename still carry the dotted spelling
(`filesystem.read`). Those are accepted on input boundaries
(`ToolRegistry::resolve_tool_id`, `canonical_tool_id`) and never written to new
state.

Прикреплённые PNG, JPEG и WebP отправляются как image input в формате
OpenAI-compatible Chat Completions. Доступность анализа определяется выбранной
моделью провайдера; модели без vision могут отклонить такой запрос.

## UnoRouter

UnoRouter uses the shared OpenAI-compatible chat transport. Create an API key
in [UnoRouter](https://unorouter.com/) and select the UnoRouter profile in
provider settings or as the primary or fallback Hive provider. Hive credentials
are independent of global chat credentials. Model discovery uses `/v1/models`
with the configured key; model IDs ending in `:free` are free according to the
provider's [quickstart](https://unorouter.com/ru/docs/platform/quickstart).
Other model IDs default to paid; no automatic free-access probe is enabled.
The global provider settings and both Hive routes expose free/paid catalog filters.
Saving a Hive key refreshes its catalog using the live credential snapshot.

## DeepSeek

The DeepSeek profile (`https://api.deepseek.com/v1`) currently serves two
models:

| Model ID | Version | Thinking mode | Vision | Context / max output |
| --- | --- | --- | --- | --- |
| `deepseek-flash(1)` | DeepSeek-V4.1-Flash-1017 | both, thinking by default | ✓ | 1M / 384K |
| `deepseek-v4-pro` | DeepSeek-V4-Pro-0813 | both, thinking by default | ✗ | 1M / 384K |

Both models support JSON output, tool calls and the Responses API; FIM
completion is available in non-thinking mode only. The model ID is picked from
the provider's live catalog; if discovery is unsupported, the ID is entered
manually as shown above.

Prompt caching is automatic: a repeated prefix is served from DeepSeek's cache
and billed at the cache-hit rate, while the response reports
`prompt_cache_hit_tokens` (and `prompt_tokens_details.cached_tokens` on the
combined usage object). EvoHime stores the reported prompt, completion and
cache-hit counts in the append-only `context_ledger_usage` row, and the Hive
budget projection prices the current UTC day with peak/off-peak tariffs. A
missing cache-hit count is treated as a cache miss, never as a discount.

Chat and Hive keep tool declarations in stable ID order and place fresh
retrievals after conversation history. Scratchpad observations follow complete
tool batches, before a pending user turn. For `gpt-*` and `openai/gpt-*` the
gateway sends `prompt_cache_key` derived from the model and the first 4096
bytes of system policy. A 400/422 naming this parameter disables the hint for
that model on the provider instance and retries without it. This is routing
affinity only; the provider determines hits. Missing usage is not a measured zero.

DeepSeek also exposes an Anthropic-format endpoint at
`https://api.deepseek.com/anthropic`. EvoHime currently talks to DeepSeek only
through the OpenAI-compatible chat transport.

## Cloudflare Workers AI

For Cloudflare, enter the 32-character hexadecimal Account ID separately from
the API token. EvoHime builds the account-scoped base URL and model-discovery
request from that ID; the host and path are not editable. For model discovery
and inference, create a token with `Workers AI - Read` and `Workers AI - Edit`
permissions. See Cloudflare's [Workers AI REST API setup instructions](https://developers.cloudflare.com/workers-ai/get-started/rest-api/),
[OpenAI-compatible Workers AI endpoints](https://developers.cloudflare.com/workers-ai/configuration/open-ai-compatibility/)
and [Model Search API](https://developers.cloudflare.com/api/resources/ai/subresources/models/methods/list/).

API credentials remain in the existing encrypted provider store and are sent
to Core through the supervisor environment. The renderer receives profile
identity and bounded model metadata, never the key. If a provider does not
support model discovery, catalog state is shown as `DiscoveryUnsupported`; a
manually entered model ID can still be sent to that selected profile. Missing
capability data remains unknown and is not treated as provider confirmation.
