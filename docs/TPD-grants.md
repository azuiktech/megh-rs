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

- `migrations/{postgres,sqlite}/0001_initial.sql`: `tenant_roles (tenant_id, name, grants)`, key `(tenant_id, name)`, `grants` a JSON array in `text`; `clients.grants`. `clients.role` (S6a, nullable) is reused; `tenant_members` already had `role` and `grants`.
- `src/auth/grant.rs`: `Grant::covered(held, given)`: every grant in `given` is implied by one of `held`.
- `src/tenant/roles.rs`: `Role { tenant_id, name, grants }`, `Permit { role, grants }`; `Tenants::roles(tenant_id)` (by name), `put_role(role)` (makes it or replaces its grants), `delete_role(tenant_id, name)`, `grants(tenant_id, role: Option<&str>, own)`: the role's grants in that tenant, then `own`; no role, or a role the tenant has not defined, matches nothing. `Member`'s `grants` column is read with the same parser.
- `src/tenant/routes.rs`: `megh::tenant::router()`, the five routes above, each documented with its grants (`roles:update:staff`, `members:permit:{id}`, `clients:permit:{id}`, ...). `PUT` checks the role's grants, `:permit` the role's grants plus the own grants, against the caller's (`Vec<Grant>` from `jwt_session`): 403 when any is not covered. `:permit` on a member or live client the tenant does not have is 404. `:permit` is an AIP-136 custom method (`megh::booking::rewrite_aip_136`).
- `src/auth/token.rs`:
  - `JwtSession::issue(member, grants, requested)`: the token carries `grants`, or `requested` when given.
  - Renewal from a session: the member's role grants, then its own.
  - `issue_client(tenant_id, client_id)` is async (`TokenError`: `Tenant` or `Signing`): the client's role grants and its own; a client not yet stored has the role the business's `mint` gives it (#341). `CLIENT_GRANTS` and the added `tenants:read:{tenant_id}` are removed.
- `src/auth/client_credentials.rs`: a machine's token holds its role's grants and its own; a requested `scope` must be covered by them.
- `src/messaging/identity.rs`: a guest is written with its token's role (#341). `MessagingError::Token` holds a `TokenError`.
- megh sets no role name (#341).
- Examples (`examples/common/identity.rs`): the salon puts its `guest` and `client` roles through `PUT /roles` and makes Ada a `client`; `tenant::router()` is mounted.
- Tests: `tests/tenant_roles_test.rs` (12 on SQLite and Postgres, 1 unit): `covered`; put, list, delete; role then own grants; the 403s and 404; member and client `:permit`; a client token with role and own grants, none without a role; a renewed member token; a machine token (its role given by `permit_member`), narrowed. `messaging_identity_test.rs`: tenants define `walk-in` and `client`; a known client's token is its role's grants; a written guest has the role its `mint` gave, `walk-in`.
- Run live (scratch server, real Postgres and HTTP, bearer tokens): `PUT` a role the caller covers 200, one it does not 403; `:permit` by a narrow member 403, by the owner 200 with the row changed; a client with no role has an empty scope and is 403, after `:permit` its token carries the role's and its own grants and is 200; `DELETE` 200; unknown member 404. The three identity examples book end to end with the roles put through the API. Not run in a real browser.

## Decided, not built

Nothing.

## Open
- Security: `POST` and `PATCH /tenants/{t}/clients` accept `role` (S6a), so a member with `clients:create` or `clients:update` can give a client any role, wider than its own grants, without `:permit` and its cover check. To be closed by a general mechanism for fields that cannot be updated through the generic routes.
- Whether `clients.role` (nullable) becomes mandatory.
- The `Member` extension path of `authorizer` checks `Member::has_grant`, the member's own grants only, not its role's. Applications that insert a `Member` instead of using `jwt_session` do not see role grants.
- A token keeps the grants it was issued with until it expires; a changed role or changed grants apply at the next renewal.

---

# No hardcoded role names (issue #341)

## Scope
megh names no role (PRD 5). The business gives roles through its hooks: when a tenant is created (its roles and their grants), when a member is added (the creator included) and when a client is minted (its role, carried in its token before the client is stored). Removed: `guest` (`token.rs`, `identity.rs`), `owner` (`Tenants::create`), `machine` (`register_machine`, `UserRepo::machine`'s lookup), the `member` default of `tenant_members.role`.

## Built

How it is called: the business's hooks, given to megh once.

```rust
fn lifecycle(db: Db, change: Change) -> Pin<Box<dyn Future<Output = Result<(), LifecycleError>> + Send>> {
    Box::pin(async move {
        let tenants = Tenants::new(db);
        match change {
            Change::TenantCreated(tenant) => {
                tenants.put_role(Role { tenant_id: tenant.id, name: "visitor".into(), grants: chat() }).await?;
                tenants.put_role(Role { tenant_id: tenant.id, name: "admin".into(), grants: vec!["*".into()] }).await?;
            }
            Change::MemberAdded(member) => {
                tenants.permit_member(member.tenant_id, member.id, &Permit { role: "admin".into(), grants: vec![] }).await?;
            }
            _ => {}
        }
        Ok(())
    })
}

fn mint(_: Db, _tenant_id: Uuid) -> Pin<Box<dyn Future<Output = Result<Option<String>, LifecycleError>> + Send>> {
    Box::pin(async { Ok(Some("visitor".into())) })
}

let auth = MeghAuthState { lifecycle: Some(lifecycle), ..MeghAuthState::new(pool.clone()) };
let jwt = JwtSession::new(secret, ttl, pool.clone()).with_mint(mint);
```

With no `mint`, a minted client has no role and holds nothing; with no lifecycle, a new tenant has no roles and its creator only its own `*`. `Permit` replaces the member's own grants: the hook above leaves the creator only the `admin` role's `*`.

Flow of a minted client: `POST /tenants/{t}/guests` mints a client id; `issue_client` asks `mint` for its role and the route answers the token (#345; `sub` the client, `roles` `[role]`, `scope` that role's grants); nothing is stored. Its first answer is authorized by that token; `answered` stores the client with the token's role. A stored client's token reads role and grants from its row. A reload before the first answer asks `mint` again.

- `src/tenant/lifecycle.rs`: `Mint = fn(Db, Uuid) -> Future<Result<Option<String>, LifecycleError>>`, exported as `megh::Mint`.
- `src/auth/access_token.rs`: `roles: Vec<String>` (RFC 9068 §2.2.3.1), left out when empty; a token without it decodes. `AccessToken::new(member)` puts the member's role.
- `src/auth/token.rs`: `JwtSession::with_mint(mint)`; `issue_client`: a stored client's role and own grants from its row, else `mint`'s role (none without `mint`), put in `roles`; `TokenError::Mint` when `mint` fails. The `guest` constant is removed.
- `src/tenant/member.rs`: `Member.role: Option<String>`.
- `src/tenant/tenants.rs`: `Tenants::create`: the creator has no role and own grants `["*"]`; `TenantCreated`, then `MemberAdded(creator)` run.
- `src/tenant/roles.rs`: `Tenants::permit_member` and `permit_client` are public, for hooks.
- `src/auth/user.rs`: `register_machine` gives no role; `UserRepo::machine` finds a machine by its user's provider and name.
- `src/messaging/identity.rs`, `message.rs`: `answered` stores a new client with its token's role.
- `migrations/{postgres,sqlite}/0001_initial.sql`: `tenant_members.role` has no default.
- Examples: the salon's `mint` gives `guest`.
- Tests: `tests/role_hooks_test.rs` (7 on SQLite and Postgres, 1 unit): the creator has no role and `*`; the hooks make roles and give the creator one; a member stored without a role has none; a machine has none and is found again; a minted client holds nothing without `mint`, `mint`'s role and its grants with it; a stored client's role from its row; a token without `roles` decodes. Updated for the spec: `lifecycle_test` (`MemberAdded` after `TenantCreated`), `tenant_test`, `machine_member_test`, `client_credentials_test`, `oauth_callback_test` (no role), `messaging_identity_test` (a `mint`), `tenant_roles_test` (the guest case moved here).
- Run live (scratch server, real Postgres and HTTP): a tenant created with the hooks has the business's roles and its creator `admin`; with no `mint` the guest route's token has no role and no scope and its first answer is 403; with `mint` it has `roles ["visitor"]` and that role's grants, its first answer is 200 and the client is stored with role `visitor`. The three identity examples book end to end. Not run in a real browser.

## Decided, not built

Nothing.

## Open
- `MemberAdded` for the creator runs after the tenant's commit, like every lifecycle change: a failing hook leaves the tenant and its creator stored, with no role.
