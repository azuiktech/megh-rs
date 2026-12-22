//! No hardcoded role names (PRD 5, docs/TPD-grants.md, #341): megh names no role; the business gives roles through
//! its hooks: when a tenant is created, when a member is added (the creator included) and when a client is minted.

#[macro_use]
mod common;

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use megh::auth::{AccessToken, JwtSession};
use megh::tenant::{Permit, Role};
use megh::{Change, Db, LifecycleError, Member, Tenants};
use uuid::Uuid;

const SECRET: &[u8] = b"role-hooks-test-secret-of-32-byte";

type Done = Pin<Box<dyn Future<Output = Result<(), LifecycleError>> + Send>>;
type Minted = Pin<Box<dyn Future<Output = Result<Option<String>, LifecycleError>> + Send>>;

/// The business: a new tenant gets an `admin` role with every grant, and each member added becomes an admin.
fn business(db: Db, change: Change) -> Done {
    Box::pin(async move {
        let tenants = Tenants::new(db);
        match change {
            Change::TenantCreated(tenant) => {
                tenants
                    .put_role(Role {
                        tenant_id: tenant.id,
                        name: "admin".into(),
                        grants: vec!["*".into()],
                    })
                    .await?;
            }
            Change::MemberAdded(member) => {
                tenants
                    .permit_member(
                        member.tenant_id,
                        member.id,
                        &Permit {
                            role: "admin".into(),
                            grants: vec![],
                        },
                    )
                    .await?;
            }
            _ => {}
        }
        Ok(())
    })
}

fn walk_in(_: Db, _: Uuid) -> Minted {
    Box::pin(async { Ok(Some("walk-in".into())) })
}

async fn tenant(pool: &Db) -> Uuid {
    Db::query_scalar("INSERT INTO tenants (name) VALUES ('Salon') RETURNING id")
        .fetch_one(pool)
        .await
        .unwrap()
}

fn jwt(pool: &Db) -> JwtSession {
    JwtSession::new(SECRET, Duration::from_secs(60), pool.clone())
}

fn claims(token: &str) -> AccessToken {
    let mut validation = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::HS256);
    validation.validate_aud = false;
    jsonwebtoken::decode::<AccessToken>(
        token,
        &jsonwebtoken::DecodingKey::from_secret(SECRET),
        &validation,
    )
    .unwrap()
    .claims
}

fn scope(token: &AccessToken) -> Vec<String> {
    token
        .grants()
        .iter()
        .map(|grant| grant.as_str().to_string())
        .collect()
}

dual!(a_creator_has_no_role_and_its_own_every_grant);
async fn a_creator_has_no_role_and_its_own_every_grant(pool: Db) {
    let owner = Uuid::now_v7();

    let created = Tenants::new(pool.clone())
        .create("Ann's", owner)
        .await
        .unwrap();

    let members = Tenants::new(pool).memberships(owner).await.unwrap();
    assert_eq!(
        (
            members[0].tenant_id,
            members[0].role.clone(),
            members[0].grants.clone()
        ),
        (created.id, None, vec!["*".to_string()])
    );
}

dual!(the_business_makes_roles_and_gives_the_creator_one_through_its_hooks);
async fn the_business_makes_roles_and_gives_the_creator_one_through_its_hooks(pool: Db) {
    let owner = Uuid::now_v7();

    let created = Tenants::new(pool.clone())
        .with_lifecycle(Some(business))
        .create("Ann's", owner)
        .await
        .unwrap();

    let tenants = Tenants::new(pool);
    assert_eq!(
        tenants.roles(created.id).await.unwrap(),
        [Role {
            tenant_id: created.id,
            name: "admin".into(),
            grants: vec!["*".into()]
        }]
    );
    assert_eq!(
        tenants.memberships(owner).await.unwrap()[0].role.as_deref(),
        Some("admin")
    );
}

dual!(a_member_stored_without_a_role_has_none);
async fn a_member_stored_without_a_role_has_none(pool: Db) {
    let salon = tenant(&pool).await;
    let user = Uuid::now_v7();
    Db::query("INSERT INTO tenant_members (tenant_id, user_id) VALUES ($1, $2)")
        .bind(salon)
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();

    let members: Vec<Member> = Tenants::new(pool).memberships(user).await.unwrap();

    assert_eq!(members[0].role, None);
}

dual!(a_machine_has_no_role_and_is_found_again_by_name);
async fn a_machine_has_no_role_and_is_found_again_by_name(pool: Db) {
    let salon = tenant(&pool).await;
    let users = megh::UserRepo::new(&pool);

    let first = users
        .machine(salon, "agent", vec!["messages:*".into()])
        .await
        .unwrap();
    let again = users.machine(salon, "agent", vec![]).await.unwrap();

    assert_eq!(first.role, None);
    assert_eq!(again.id, first.id);
}

dual!(a_minted_client_holds_nothing_without_a_mint_hook);
async fn a_minted_client_holds_nothing_without_a_mint_hook(pool: Db) {
    let salon = tenant(&pool).await;
    Tenants::new(pool.clone())
        .put_role(Role {
            tenant_id: salon,
            name: "guest".into(),
            grants: vec!["messages:create".into()],
        })
        .await
        .unwrap();
    let jwt = jwt(&pool);

    let issued = jwt.issue_client(salon, Uuid::now_v7()).await.unwrap();

    let token = claims(&issued.jwt);
    assert_eq!(
        (token.roles.clone(), scope(&token)),
        (Vec::<String>::new(), Vec::<String>::new()),
        "megh names no role, not even guest"
    );
}

dual!(a_minted_client_holds_the_role_the_mint_hook_gives_in_its_token);
async fn a_minted_client_holds_the_role_the_mint_hook_gives_in_its_token(pool: Db) {
    let salon = tenant(&pool).await;
    Tenants::new(pool.clone())
        .put_role(Role {
            tenant_id: salon,
            name: "walk-in".into(),
            grants: vec!["messages:create".into()],
        })
        .await
        .unwrap();
    let jwt = jwt(&pool).with_mint(walk_in);

    let issued = jwt.issue_client(salon, Uuid::now_v7()).await.unwrap();

    let token = claims(&issued.jwt);
    assert_eq!(
        (token.roles.clone(), scope(&token)),
        (
            vec!["walk-in".to_string()],
            vec!["messages:create".to_string()]
        )
    );
}

dual!(a_stored_clients_role_comes_from_its_row_not_the_mint_hook);
async fn a_stored_clients_role_comes_from_its_row_not_the_mint_hook(pool: Db) {
    let salon = tenant(&pool).await;
    Tenants::new(pool.clone())
        .put_role(Role {
            tenant_id: salon,
            name: "patient".into(),
            grants: vec!["appointments:read".into()],
        })
        .await
        .unwrap();
    let ada: Uuid = Db::query_scalar("INSERT INTO clients (tenant_id, id, first_name, last_name, name, role) VALUES ($1, $2, 'Ada', 'L', 'Ada', 'patient') RETURNING id")
        .bind(salon)
        .bind(Uuid::now_v7())
        .fetch_one(&pool)
        .await
        .unwrap();
    let jwt = jwt(&pool).with_mint(walk_in);

    let issued = jwt.issue_client(salon, ada).await.unwrap();

    let token = claims(&issued.jwt);
    assert_eq!(
        (token.roles.clone(), scope(&token)),
        (
            vec!["patient".to_string()],
            vec!["appointments:read".to_string()]
        )
    );
}

#[test]
fn a_token_without_roles_still_decodes() {
    let old = serde_json::json!({"sub": Uuid::now_v7(), "iss": "megh", "aud": ["t"], "exp": 1, "iat": 0, "scope": "a:b"});
    let token: AccessToken = serde_json::from_value(old).unwrap();
    assert!(token.roles.is_empty());
}
