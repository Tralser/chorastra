# Respecting AI providers' rules and limits

Synodia coordinates AI services that belong to other companies: Anthropic (Claude), OpenAI (ChatGPT/Codex),
Google (Gemini/Antigravity) and others. **Our goal is to get more useful work out of the plans you already
pay for, entirely within each provider's terms, usage policies and limits.** Synodia never bypasses or works
around provider limits. When the provider says stop, Synodia stops.

Synodia is an independent project. It is not affiliated with, endorsed by or sponsored by any of these
companies, and their names and trademarks belong to them.

## What Synodia does

- **Only official clients.** Synodia calls each provider through its official CLI (`codex`, `claude`, `agy`)
  in the documented non-interactive modes, or through local models running on your machine. It does not
  scrape web chats, automate a browser against a provider's site, or use private or reverse-engineered APIs.
- **Your own account, signed in by you.** Each CLI keeps its own login. Synodia never asks for, reads,
  stores, copies or logs passwords, API keys or session tokens. It does not create accounts and does not
  manage credentials.
- **Limits are respected, not worked around.**
  - Quotas are read only through mechanisms the provider offers, such as Codex's app server, `agy usage`
    and Claude's rate-limit events, and they cost no tokens.
  - Synodia keeps a reserve below the limit and does not send to a provider that has reached it.
  - When a provider reports a limit, the attempt stops and waits. Synodia never retries in a loop to
    squeeze past it.
  - A brake caps how many paid calls can go out in a short period.
  - Synodia never buys extra credits, never triggers paid top-ups, and never calls endpoints that reset or
    extend a limit.
- **No account rotation.** Synodia does not switch between several accounts of the same provider to stretch a
  quota. Each provider is one account: the one you signed in with. For clients whose weekly quota reset
  dates can be observed (Antigravity), Synodia derives a non-secret fingerprint from those dates and blocks
  sending if they change prematurely before renewal, until you confirm the account.
- **Personal use stays personal.** The interface listens only on your own machine (loopback), behind a
  per-session token. Synodia does not resell, share or expose your subscriptions to other people or
  services.
- **Paid use is opt-in.** Commercial providers are disabled until you enable them. Routing work to them
  automatically needs a second, separate setting.
- **Your data choices travel with each request.**
  - Data marked as work data is never sent to a personal commercial plan.
  - Free cloud tiers only receive public or synthetic data.
  - Each request records which provider received what.
- **One provider is never used to bypass another's restrictions.** Automatic fallback between the providers
  you configured only reacts to outages, timeouts and exhausted quotas. When a provider declines a request,
  you see its answer. Synodia does not resend the request elsewhere to get around the refusal.

## What you are responsible for

You use Synodia under your own agreements with each provider. Please read and follow them, including their
usage policies and any limits on automated or programmatic use of your plan:

- Anthropic: [Consumer Terms](https://www.anthropic.com/legal/consumer-terms) ·
  [Usage Policy](https://www.anthropic.com/legal/aup) ·
  [Claude Code Legal and Compliance](https://code.claude.com/docs/en/legal-and-compliance)
- OpenAI: [Terms of Use](https://openai.com/policies/terms-of-use) ·
  [Usage Policies](https://openai.com/policies/usage-policies) ·
  [Codex Developer Docs](https://developers.openai.com/codex)
- Google: [Terms of Service](https://policies.google.com/terms) ·
  [Generative AI Prohibited Use Policy](https://policies.google.com/terms/generative-ai/use-policy) ·
  [Antigravity Additional Terms](https://antigravity.google/terms)

## If something here conflicts with a provider's rules

Providers change their terms. Synodia's features are reviewed against them, and any feature found to conflict
with a provider's terms or limits will be changed or removed. No change that weakens a point on this page is
made.
