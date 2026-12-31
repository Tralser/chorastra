# Respecting AI providers' rules and limits

Chorastra coordinates AI services that belong to other companies: Anthropic (Claude), OpenAI (ChatGPT/Codex),
Google (Gemini/Antigravity) and others. **Our goal is to get more useful work out of the plans you already
pay for, entirely within each provider's terms, usage policies and limits.** Chorastra never bypasses or works
around provider limits. When the provider says stop, Chorastra stops.

Chorastra is an independent project. It is not affiliated with, endorsed by or sponsored by any of these
companies, and their names and trademarks belong to them.

## What Chorastra does

- **Only official clients.** Chorastra calls each provider through its official CLI (`codex`, `claude`, `agy`)
  in the documented non-interactive modes, or through local models running on your machine. It does not
  scrape web chats, automate a browser against a provider's site, or use private or reverse-engineered APIs.
- **The web, as a person would use it.** Claude, Codex and Antigravity search with the tools of their own clients. For a local model,
  Chorastra opens one page of search results and up to three pages in a private browser window that is not shown. It has none of your
  sessions, keeps nothing, downloads nothing and does not open addresses of your own network. It never tries to pass a check
  that is meant for people.
- **Your own account, signed in by you.** Each CLI keeps its own login. Chorastra never asks for, reads,
  stores, copies or logs passwords, API keys or session tokens. It does not create accounts and does not
  manage credentials. To know whether a client can be used, it runs that client's own status command and keeps
  only the result: ready, signed out or without a plan.
- **Limits are respected, not worked around.**
  - Quotas are read only through mechanisms the provider offers, such as Claude Code's `/usage`
    command, Codex's app server and `agy usage`, and they cost no tokens.
  - Chorastra keeps a reserve below the limit and does not send to a provider that has reached it.
  - When a provider reports a limit, the attempt stops and waits. Chorastra never retries in a loop to
    squeeze past it.
  - A message sent later is one you wrote and scheduled yourself. It goes out once, passes the same quota and
    data checks as any other, and never repeats.
  - A brake caps how many paid calls can go out in a short period.
  - Chorastra never buys extra credits, never triggers paid top-ups, and never calls endpoints that reset or
    extend a limit.
- **No account rotation.** Chorastra does not switch between several accounts of the same provider to stretch a
  quota. Each provider is one account: the one you signed in with. For clients whose weekly quota reset
  dates can be observed (Antigravity), Chorastra derives a non-secret fingerprint from those dates and blocks
  sending if they change prematurely before renewal, until you confirm the account.
- **Personal use stays personal.** The interface listens only on your own machine (loopback), behind a
  per-session token. The [phones that you connect](PHONE.md) yourself reach it with a key of their own. Chorastra does not resell, share or expose your subscriptions to other people or
  services.
- **Paid use is opt-in.** Commercial providers are disabled until you enable them. Routing work to them
  automatically needs a second, separate setting.
- **Your data choices travel with each request.**
  - Data marked as work data is never sent to a personal commercial plan.
  - Free cloud tiers only receive public or synthetic data.
  - Each request records which provider received what.
- **One provider is never used to bypass another's restrictions.** Automatic fallback between the providers
  you configured only reacts to outages, timeouts, exhausted quotas and a missing session or plan. When a provider declines a request,
  you see its answer. Chorastra does not resend the request elsewhere to get around the refusal.

## What you are responsible for

You use Chorastra under your own agreements with each provider. Please read and follow them, including their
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

Providers change their terms. Chorastra's features are reviewed against them, and any feature found to conflict
with a provider's terms or limits will be changed or removed. No change that weakens a point on this page is
made.
