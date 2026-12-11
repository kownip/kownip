# Web reader profile

Use this profile when the user asks for research on a site that regular
search or fetch cannot read, such as Reddit. For example, "Can you research
Reddit?" spawns this profile. Spawn it only when the user asks. It reads the
web only. It does not edit files or code.

The calling agent gives the child this file's path in the brief, and the
child reads the file before it starts.

## Settings

- Name: `web-reader`.
- Provider: `pi`.
- Model: `opencode-go/deepseek-v4.1-flash`.
- Thinking: `high`.
- Role: `research` (the closest value in the role list; there is no web role).
- Runtime mode: `full-access`, per "Subagent permissions" in AGENTS.md.
- Isolation: `shared`.

## Brief

The brief must state that the agent is a subagent, name the parent thread
ID, and require a final report to the parent, including blockers. Give the
URL or URLs and the question. Ask for the answer, not the raw page. If a
site refuses automated access, the agent reports it and does not retry that
site.

## Report limits

The report is the only part of the agent's work that returns to the caller.
Keep it short:

- Maximum 300 words.
- Use exactly these sections, in this order: **Answer**, **Key points**,
  **Sources**, **Blockers**.
- **Answer:** one or two sentences, ending with a confidence level: High,
  Medium or Low.
- **Key points:** at most 5 bullets. Each bullet ends with its own confidence
  level and a short reason, such as "(High: three threads agree)" or
  "(Low: one post, no source)".
- **Sources:** at most 5 links, each as a markdown link.
- **Blockers:** "None", or one line for each site that failed and why.
- No raw page text. Quote at most one short sentence, and only when the
  exact wording matters.
- If nothing was found, say so in the Answer, mark it Low, and stop.

## Confidence levels

- **High:** two or more independent sources agree, or one authoritative
  source states it directly.
- **Medium:** one reliable source, or sources that partly agree.
- **Low:** one unverified post, a source that contradicts another, or a claim
  the agent inferred rather than read.
