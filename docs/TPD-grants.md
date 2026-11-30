# TPD — Grants per resource level

Status: `[x]` done (PR pending, issue #67). Extends F7 of [TPD-authentication-authorization](TPD-authentication-authorization.md). Supersedes the approach of #65 / #66.

## Why
Resource-oriented APIs ([Google API design guide](https://cloud.google.com/apis/design)) nest resources and add custom verbs:

```
GET    /v1/organizations/{organization}
POST   /v1/organizations/{organization}/courses
PATCH  /v1/organizations/{organization}/courses/{course}
POST   /v1/organizations/acme:activate
```
Each level is its own resource with its own rule. The authorizer derived one grant from the last segment, which also got routes with a leading parameter wrong (#65).

## Grant format (unchanged, same as megh-go)
`resource:action:instance`. Each part may be `*`, or a comma list (`read,write,batchCreate`, `1,2,5`); trailing parts may be omitted (all); matching is case-insensitive. `Grant` and `Grant::implies` do not change.

## Interface
```rust
pub fn request_grants(method: &str, matched_template: &str, uri_path: &str) -> Vec<Grant>;
```
`authorizer` requires **every** grant in the list to be implied by the member's grants (a `Member`'s, else the `Vec<Grant>` extension). 401, 403 and 404 are as before. `request_grant` (one grant) stays as it is and is no longer used by `authorizer`.

## Derivation
The matched template says which path segments are ids; the request path gives the values. Under `Router::nest` the path is the original URI (`OriginalUri`), so the two align.

1. A literal template segment is a **resource** when a `{param}` follows it or it is the last segment. Other literals (`v1`, `api`) are prefixes and produce no grant. A `{param}` is the **id** of the resource before it.
2. The last path segment may end in `:verb`. The verb is cut off; the rest is that segment's value or name (`acme:activate` → id `acme`; `organizations:batchCreate` → resource `organizations`).
3. Action (confirmed by the owner): the leaf level (the last resource) uses the verb if there is one, else the HTTP method (`POST` create, `PUT`/`PATCH` update, `DELETE` delete, otherwise read). **Every ancestor level uses `read`.** 
4. Instance: the id value, or none for a level without an id (list, create), which only a grant with `*` or no instance satisfies.

| Request | Grants required |
|---|---|
| `GET /v1/organizations/acme` | `organizations:read:acme` |
| `POST /v1/organizations` | `organizations:create` |
| `POST /v1/organizations/acme:activate` | `organizations:activate:acme` |
| `POST /v1/organizations:batchCreate` | `organizations:batchcreate` |
| `GET /v1/organizations/o/courses/c/lessons/l` | `organizations:read:o`, `courses:read:c`, `lessons:read:l` |
| `PATCH /v1/organizations/o/courses/c/lessons/l` | `organizations:read:o`, `courses:read:c`, `lessons:update:l` |
| `POST /v1/organizations/o/courses` | `organizations:read:o`, `courses:create` |
| `POST /v1/organizations/o/courses/c:publish` | `organizations:read:o`, `courses:publish:c` |

A grant `organizations:read,activate:*` satisfies both the `GET` and the `:activate` rows. A grant on one level implies nothing about another: `organizations:*` does not satisfy `courses:read:c`. No action implies another either: `update` is not `read`, so a member who may edit a lesson also needs `read` on its parents, and on the lesson itself for a `GET`, listed explicitly (`lessons:read,update:l`).

## Not in this change
Checking that the id in `organizations/{o}` is the member's own organization; porting the rule to megh-go; migrating stored grants in applications.

## Verification
`tests/request_grants_test.rs` (the table above, prefixes, case, nesting) and `tests/authorizer_levels_test.rs` (the middleware: independent levels, comma lists, custom verbs, `nest`).

---

# Tenant roles (issue #339)

## Scope
Grants are the tenant's (PRD 5). A tenant defines roles, each a set of grants. Each member and client has one role and may hold grants of its own; it may do what either allows. The member who creates a tenant gets `*` in it. A member gives only grants its own grants cover. megh gives no other grant.

## Built

How it is called: the owner (or any member whose grants allow it) defines the tenant's roles, then gives each member and client a role and grants of its own.

```
PUT    /tenants/{tenant_id}/roles/staff                 {"grants": ["tenants:read", "invoices:*"]}
GET    /tenants/{tenant_id}/roles
DELETE /tenants/{tenant_id}/roles/staff
POST   /tenants/{tenant_id}/members/{member_id}:permit {"role": "staff", "grants": ["invoices:read:123"]}
POST   /tenants/{tenant_id}/clients/{client_id}:permit {"role": "patient", "grants": ["appointments:read:5678"]}
```

```
member 123: role staff, grants ["invoices:read:123"]  → scope "tenants:read invoices:* invoices:read:123"
```

- `migrations/{postgres,sqlite}/0013_roles.sql`: `tenant_roles (tenant_id, name, grants)`, key `(tenant_id, name)`, `grants` a JSON array in `text`; Postgres adds `clients.grants` (SQLite has it in `clients`, `0004`). `clients.role` (S6a, nullable) is reused; `tenant_members` already had `role` and `grants`.
- `src/auth/grant.rs`: `Grant::covered(held, given)`: every grant in `given` is implied by one of `held`.
- `src/tenant/roles.rs`: `Role { tenant_id, name, grants }`, `Permit { role, grants }`; `Tenants::roles(tenant_id)` (by name), `put_role(role)` (makes it or replaces its grants), `delete_role(tenant_id, name)`, `grants(tenant_id, role: Option<&str>, own)`: the role's grants in that tenant, then `own`; no role, or a role the tenant has not defined, matches nothing. `Member`'s `grants` column is read with the same parser.
- `src/tenant/routes.rs`: `megh::tenant::router()`, the five routes above, each documented with its grants (`roles:update:staff`, `members:permit:{id}`, `clients:permit:{id}`, ...). `PUT` checks the role's grants, `:permit` the role's grants plus the own grants, against the caller's (`Vec<Grant>` from `jwt_session`): 403 when any is not covered. `:permit` on a member or live client the tenant does not have is 404. `:permit` is an AIP-136 custom method (`megh::booking::rewrite_aip_136`).
- `src/auth/token.rs`:
  - `JwtSession::issue(member, grants, requested)`: the token carries `grants`, or `requested` when given.
  - Renewal from a session: the member's role grants, then its own.
  - `issue_client(tenant_id, client_id)` is async (`TokenError`: `Tenant` or `Signing`): the client's role grants and its own; a guest not yet written holds the `guest` role's. `CLIENT_GRANTS` and the added `tenants:read:{tenant_id}` are removed.
- `src/auth/client_credentials.rs`: a machine's token holds its role's grants and its own; a requested `scope` must be covered by them.
- `src/messaging/identity.rs`: a guest is written with role `guest`. `MessagingError::Token` holds a `TokenError`.
- Role names megh sets: the creator `owner` (own grants `["*"]`), a guest `guest`, a machine `machine`. What each may do is what the tenant gives the role.
- Examples (`examples/common/identity.rs`): the salon puts its `guest` and `client` roles through `PUT /roles` and makes Ada a `client`; `tenant::router()` is mounted.
- Tests: `tests/tenant_roles_test.rs` (12 on SQLite and Postgres, 1 unit): `covered`; put, list, delete; role then own grants; the 403s and 404; member and client `:permit`; a client token with role and own grants, none without a role, a guest's from the `guest` role; a renewed member token; a machine token, narrowed. `messaging_identity_test.rs`: tenants define `guest` and `client`; a known client's token is its role's grants; a written guest has role `guest`.
- Run live (scratch server, real Postgres and HTTP, bearer tokens): `PUT` a role the caller covers 200, one it does not 403; `:permit` by a narrow member 403, by the owner 200 with the row changed; a client with no role has an empty scope and is 403, after `:permit` its token carries the role's and its own grants and is 200; `DELETE` 200; unknown member 404. The three identity examples book end to end with the roles put through the API. Not run in a real browser.

## Decided, not built

Nothing.

## Open
- Security: `POST` and `PATCH /tenants/{t}/clients` accept `role` (S6a), so a member with `clients:create` or `clients:update` can give a client any role, wider than its own grants, without `:permit` and its cover check. To be closed by a general mechanism for fields that cannot be updated through the generic routes.
- Whether `clients.role` (nullable) becomes mandatory.
- The `Member` extension path of `authorizer` checks `Member::has_grant`, the member's own grants only, not its role's. Applications that insert a `Member` instead of using `jwt_session` do not see role grants.
- A token keeps the grants it was issued with until it expires; a changed role or changed grants apply at the next renewal.
