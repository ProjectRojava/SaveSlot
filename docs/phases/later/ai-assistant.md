# Parked: AI assistant (AI-1–AI-6)

| | |
|---|---|
| **Status** | Parked: not scheduled. The owner decided not to add AI yet (2026-12-13) |
| **Was** | Part of Phase 17 (v0.9), section 17.9 |
| **Roadmap refs** | [§7.14 AI](../../roadmap.md#714-ai-assistant-ai), [§8 Security](../../roadmap.md#8-security-privacy-and-safety), [§13 V10](../../roadmap.md#13-risks-and-open-questions), [§14 Beyond v0.10](../../roadmap.md#14-beyond-v010) |
| **Feature IDs** | AI-1–AI-6 |

The plan as it stood in Phase 17, kept so it can be picked up when the owner schedules it. It becomes a phase file in a release folder only then, and is checked against the code and the roadmap as they are at that time. Until then, no AI code, `saveslot-ai` crate, `ai` feature or provider setting is added.

## Goal

An opt-in AI assistant helps write and explain SQL without ever sending data the user did not approve.

## Decisions

- **ADR: AI integration.** Provider trait, request building, consent filter as a pure function over the model, audit log schema; no AI code compiled without the `ai` feature (inert until the user enables it).

## Work breakdown

- [ ] Off by default. Enabling requires choosing a provider and reading a consent screen explaining what can be sent.
- [ ] Providers (AI-1): Anthropic Messages API, OpenAI-compatible chat completions (custom base URL), local Ollama / llama.cpp server; keys in the keychain; model picker per provider; timeouts and streaming responses.
- [ ] Consent filter (AI-2): per data source level (`None`, `Names`, `Structure`, `StructureAndComments`); the filter builds the context payload from the model; row data is included only when the user explicitly attaches a result (shows a preview of exactly what will be sent, with a row cap). Property tests: for any model and consent level, the payload contains nothing above that level and never cell values unless attached.
- [ ] Features: NL → SQL in the editor (AI-3) with the result inserted as a diff the user accepts, then validated by `saveslot-lang` (unresolved references flagged before acceptance); explain query / plan / error (AI-4) in a side panel; error fix proposals as diffs; generate DDL, comments, and test-data generator rules (AI-5) through existing previews.
- [ ] Audit log (AI-6): every request recorded locally (time, provider, model, payload size, consent level, objects whose metadata was included, user-attached data yes/no); viewer in settings; export.
- [ ] Network inventory page (roadmap §8) shows AI provider status.

## Acceptance criteria

1. AI consent property tests pass; with consent `Names`, an NL → SQL request payload contains only object names (verified by a local mock provider in tests); the audit log lists the request.

## Testing

- Property tests on the consent filter; a mock AI provider server that records payloads.

## Risks

- **AI trust:** consent enforced in code and tested; off by default; local model option (roadmap §13 V10).

## Definition of done

Acceptance criteria green; `docs/user/ai.md` written, including the consent model and the audit log.
