# megh — Product Requirements

megh is a shared backend for app development, in the family of Firebase and PocketBase: an app brings its screens and its business rules; megh brings the parts every business app needs. Written for agents; no technology.

Marks: `✅` shipped · `[~]` partly shipped, with what is missing named · `[ ]` not started.

## Features

| # | Feature | Status | TPD |
|---|---|---|---|
| 1 | Multi-tenant: every record belongs to a tenant, the partition a business works in | ✅ | [TPD-tenants](TPD-tenants.md) |
| 2 | Subscriptions with add-ons, like a software subscription: plans, prices, seats, add-ons, cancel | ✅ | [TPD-billing](TPD-billing.md) |
| 3 | Members of a tenant; one person can be a member of many tenants | [~] members and token done; invites, auto-join and onboarding missing | [TPD-tenants](TPD-tenants.md) |
| 4 | Simple entity system over the database with audit: typed rows, generic create/read/update/delete, paging and filters, soft delete, row-change audit. Every feature compiles and works on PostgreSQL and on SQLite; the database is chosen at start-up from its URL. Not an ORM and not meant to become one | ✅ | [TPD-persistence](TPD-persistence.md), [TPD-booking](TPD-booking.md), [TPD-audit](TPD-audit.md), [TPD-soft-delete](TPD-soft-delete.md) |
| 5 | Path-based authorization: a grant names a resource, an action and optionally an instance; the route decides which grant a call needs. Grants are the tenant's: a tenant defines roles, each a set of grants; each member and client has one role and may hold grants of its own, and may do what either allows. The member who creates a tenant gets `*` in it. A member may give only grants its own grants cover. megh gives no other grant. megh names no role: the business gives roles through its hooks: when a tenant is created (its roles and their grants), when a member is added (the creator included) and when a client is minted (its role, carried in its token before the client is stored) | [~] a client's role can still be set through the generic client routes without the cover check | [TPD-authentication-authorization](TPD-authentication-authorization.md), [TPD-grants](TPD-grants.md) |
| 6 | Sign-up and login: OAuth providers and basic (password) login; machines sign in with client credentials | ✅ | [TPD-authentication-authorization](TPD-authentication-authorization.md) |
| 7 | Front-end SDK for sign-up and login | [~] OAuth popup flow done; basic login in the SDK not confirmed | [TPD-authentication-authorization](TPD-authentication-authorization.md) |
| 8 | Products and inventory: products with a price history, stock per tenant that sales and purchases change | [~] | [TPD-booking](TPD-booking.md), [TPD-billing](TPD-billing.md) |
| 9 | Booking: services, providers, resources, clients, schedules, availability search, book, cancel, reschedule | [~] reschedule not confirmed | [TPD-booking](TPD-booking.md) |
| 10 | Durable events: events are held in the database, not in memory; each is delivered exactly once in practice (very high probability); back pressure on slow consumers; events are held while a connection is poor, for front ends and for back-end consumers | [~] live push and catch-up from memory done; database storage, back pressure and holding for back-end consumers not started | [TPD-events](TPD-events.md) |
| 11 | Messaging between a user and the business's agent (below) | [~] surfaces, forms from a schema, labels, attachments, client identity, sending, events, catch-up, reactions, reply-to and the web chat done; quick-reply-style template limits not enforced | [TPD-messaging](TPD-messaging.md) |
| 12 | Invoicing and payment: one trade from RFQ to quote, order, invoice and receipt, raised by the buyer or the seller and negotiated by revising it; lines, taxes, numbering (a draft has a draft number; a trade takes its number when it is first sent, without gaps across the tenant's sent trades, and keeps it for life; the prefix is chosen by the app: the business's name shortened (the default), the counterparty's name shortened, or the app's own function), payments, refunds | [~] the other tenant answering a trade between two tenants missing | [TPD-billing](TPD-billing.md) |
| 13 | Model tools: optional routes an app binds for an AI agent. Each tool is one request projected onto one or more existing operations, and its answer projected from theirs. No tool takes or answers an id: a client is named by its fields, an appointment by its client and start, an invoice by its number (a draft has a draft number). Who a client is, is each tenant's preference. A name that matches more than one thing changes nothing and lists the candidates. A trade is made, its lines changed and moved from stage to stage by tools too. megh does not serve MCP | ✅ | [TPD-model-tools](TPD-model-tools.md) |

## Messaging (feature 11)

Messaging is for support, appointment booking, product purchase and the like: a user talking to the business's agent, usually an AI agent. It is **not a user-to-user chat room**. Modelled on the Facebook Messenger, Twilio and WhatsApp connectors. The user writes free text; the agent answers with text, attachments and structured forms (a2ui 1.0). Its design lives in its own TPD.

| # | Feature | Status |
|---|---|---|
| 11.1 | Conversation: between a client of the tenant (guest, prospect or client) and a member of the tenant (staff, provider, or a machine such as an agent) | ✅ |
| 11.2 | Messages: free text and attachments from user and system; reply-to. The user browses for files and attaches one or more to a message, as in Slack. Each attachment shows a preview, as an image, audio or video where it is one, plus a download button for every file. An attachment is referenced in the form the agent's model takes as file data; serving the file to the model is the agent framework's job, not megh's. Attachment size cap configurable | ✅ |
| 11.3 | Labels: a message may carry labels, plain strings shown with it | ✅ |
| 11.4 | Indicators: typing, the agent thinking, sent/read | ✅ |
| 11.5 | Structured messages: the agent sends any a2ui 1.0 surface; the user fills or answers it | ✅ |
| 11.6 | Canned templates as surfaces (after Messenger): quick replies (up to 13), button template (text and up to 3 buttons), carousel (up to 10 cards), receipt: an invoice or payment shown as a filled form | [~] buttons, quick replies (up to 13, each with an optional icon), carousel and receipt through the builder; no button-template or carousel limits |
| 11.7 | Ready-made surfaces: (1) pick products/services/providers with optional count; (2) login/logout as member; (3) open times per product/service; (4) calendar for a date or range; (5) client intake, a form from the client's schema; (6) feedback: words (such as excellent/good/bad), icons (such as stars) or a slider of n stops, optional text and attachment; (7) approve/reject with field name: value; (8) any generic a2ui surface: a schema, optionally with data filled | [~] all as builders; feedback without attachment |
| 11.8 | Client identity: every chat belongs to a client of the tenant, and "login" means only finding that client; megh has no sign-in for clients. (A) A visitor chats at once as a guest, a client with placeholder names. When the chat later shows who they are (intake, email or phone), the guest's chat moves to the matching client and the guest is removed; with no match, the guest becomes that client. (B) The app asks who the visitor is before the chat, matching an existing client or creating one. (C) An app whose user is already a known client opens the chat as that client. Checking that a visitor is who they say (such as a one-time code) is the app's choice, not megh's. A visit writes nothing: a guest is written only when it first answers, and the same browser stays the same guest across reloads | ✅ |
| 11.9 | Agents are machine members using the same interface; megh holds no AI logic | ✅ |
| 11.10 | Delivery: live push; a reconnecting client receives everything still pending | ✅ |
| 11.11 | Web UI: an embeddable chat widget: thread, composer, indicators, surface renderer, a greeting for a visitor with no history; host apps style it. A visitor talks to one business, so there is no conversation list | ✅ |
| 11.12 | Reactions: either side reacts to a message with an emoji; reactions are kept | ✅ |
| 11.13 | Events: megh defines a few stock events (opened, typing, thinking, read, reaction, moved); every other event and its payload is the app's, in both directions | ✅ |
| 11.14 | Entities as a2ui components: an entity can be given to an agent as a custom a2ui component, described by its own schema; fields an agent never shows are left out by default, and the caller may leave out more or keep them | ✅ |

## Future scope

- External messaging connectors: Facebook Messenger, Twilio, WhatsApp map external threads onto conversations. Open: whether a messaging window (Messenger: 24 hours, 7 days for a human agent) applies to them.
