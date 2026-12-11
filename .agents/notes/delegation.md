# Delegation and subagents

Read when you plan to delegate work or spawn a subagent.

## Scouting (standing practice)

Delegate all menial, noisy work to a scout. Never do it in the main thread.

- Logs, stack traces, crash analysis.
- Test, build, lint, typecheck and benchmark runs, and their results.
- Wide searches across the repo or another repo.
- Big files, big diffs, web pages, changelogs, dependency checks.
- Bulk edits and migrations whose diffs nobody reads line by line.
- Summaries of docs, release notes or PR diffs.

Rule: huge input, tiny answer. Ask the scout for exactly what you need (a verdict, a
list, a quoted line, a failing test name).

- The scout is a lesser model of your own harness family (Claude Code: Haiku;
  Codex: `gpt-6-luna`; OpenCode/T3 Code: a flash-tier or free model). If the
  harness has no smaller tier, say so. Do not run the noisy work on the main model.
- Looking through code to understand it is not volume work. Use the main thread or
  a same-tier model.
- A scout's report is a claim. Check the code that matters yourself.

## Delegation beyond scouting

Delegate parallel or implementation work only when the user asks, and as they say.
Use the delegation tools your harness provides. Keep nesting shallow. Fence off
parts of the tree the subagent must not touch in the brief itself. If the harness
shows usage or quota for spawnable models, check it once before a long delegation.

## Every brief must say

1. The agent is a subagent. Name the parent (agent ID or session).
2. It must report to the parent before it stops (verdict, list, failing test name
   or blocker), through the harness's messaging mechanism.
3. It must report blockers too: what stopped it and what it needs.

Put the parent ID in the brief. The subagent cannot guess it.

When you wait on a subagent, silence does not mean it is working. Check its status.

## Permissions

Give a spawned agent full read, write and run permissions, and the provider's
unattended mode if it has one. A subagent without them stops and waits, and each
approval costs the parent context. Fence off areas in the brief, not with permissions.

## Profiles

Profiles are in `.agents/profiles/`. Give the child the profile path in its brief.
Web reader (sites that block regular search, such as Reddit):
`.agents/profiles/web-reader.md`. Spawn it only when the user asks.

## Browser tools

When a step needs a browser, use the T3 Code `preview_*` tools (deferred: load
with ToolSearch first). Close any tab you opened. Use another harness's browser
tools only if the T3 tools are not available, and say so. Do not use a browser to
check your own edits or to read public pages that search or fetch can answer.

## Paseo launch settings (delegated work in a worktree via `create_agent`)

Use these only when the user asks for delegated work through paseo:

- provider: `commandcode`, model: `deepseek/deepseek-v4.1-flash`
  (provider string `commandcode/deepseek/deepseek-v4.1-flash`)
- pass an explicit mode of `build`; the provider cannot inherit one
- set `settings.features.yolo = "on"` (approved by the user; without it an agent stalled)
- set `settings.thinkingOptionId = "high"` or `"low"`. The commandcode CLI rejects `medium`,
  although `list_models` advertises it, and the agent then errors before doing any work. Tell the
  user which level was used.
- Parallel agents each get their own worktree and branch and stay inside the packages they were
  assigned.
