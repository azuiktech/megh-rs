//! User identity models and persistence repository.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A user: who signs in, with the id and timestamps every row has.
#[crate::entity(table = "users", keys = ["id"], timestamps, soft_delete)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct User {
    pub id: Uuid,
    pub account_id: Option<String>,
    pub provider: Option<String>,
    pub email: String,
    pub display_name: String,
    pub photo_url: String,
}

/// Parameters for creating or updating a user identity upon login.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpsertUserInput {
    pub provider: String,
    pub account_id: String,
    pub email: String,
    pub display_name: Option<String>,
    pub photo_url: Option<String>,
}

/// Why a password could not be set or verified.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PasswordError {
    #[error("no user with that email")]
    UserNotFound,
    #[error("the user has no password")]
    NoPassword,
    #[error("wrong password")]
    WrongPassword,
    #[error("stored password hash is invalid: {0}")]
    Hash(#[from] bcrypt::BcryptError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("the app's lifecycle function failed: {0}")]
    Lifecycle(crate::tenant::LifecycleError),
}

/// The `provider` of a machine's user row.
pub(crate) const MACHINE: &str = "megh";

/// A new machine's credentials. The secret cannot be read again.
pub struct Registered {
    pub client_id: String,
    pub secret: String,
}

/// Compared against when the user or password is missing, so every failure costs one bcrypt verification.
static DUMMY_HASH: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    bcrypt::hash("", bcrypt::DEFAULT_COST).expect("bcrypt hashes the empty password")
});

/// The users of a database.
pub struct UserRepo<'a> {
    pool: &'a crate::Db,
    lifecycle: Option<crate::tenant::Lifecycle>,
}

impl<'a> UserRepo<'a> {
    pub fn new(pool: &'a crate::Db) -> Self {
        Self {
            pool,
            lifecycle: None,
        }
    }

    /// Runs `lifecycle` after each membership these users' changes commit.
    pub fn with_lifecycle(self, lifecycle: Option<crate::tenant::Lifecycle>) -> Self {
        Self { lifecycle, ..self }
    }

    /// Fetches a user by UUID.
    pub async fn get_by_id(&self, id: Uuid) -> Result<Option<User>, sqlx::Error> {
        crate::Db::query_as::<User>("SELECT * FROM users WHERE id = $1 AND deleted_at IS NULL")
            .bind(id)
            .fetch_optional(self.pool)
            .await
    }

    /// Finds a user by email.
    pub async fn find_by_email(&self, email: &str) -> Result<Option<User>, sqlx::Error> {
        crate::Db::query_as::<User>("SELECT * FROM users WHERE email = $1 AND deleted_at IS NULL")
            .postgres("SELECT * FROM users WHERE email = $1::citext AND deleted_at IS NULL")
            .bind(email.to_owned())
            .fetch_optional(self.pool)
            .await
    }

    /// Finds a user by the identity of the provider that first created it.
    pub async fn find_by_account(
        &self,
        provider: &str,
        account_id: &str,
    ) -> Result<Option<User>, sqlx::Error> {
        crate::Db::query_as::<User>(
            "SELECT * FROM users WHERE provider = $1 AND account_id = $2 AND deleted_at IS NULL",
        )
        .bind(provider.to_owned())
        .bind(account_id.to_owned())
        .fetch_optional(self.pool)
        .await
    }

    /// Upserts user by email: one user across providers. A deleted user is left as it is and gives `RowNotFound`.
    /// The first provider identity is kept (only filled in
    /// when unset); non-empty display name/photo are updated; inserts if not existing.
    pub async fn upsert(&self, input: &UpsertUserInput) -> Result<User, sqlx::Error> {
        let display_name = input.display_name.as_deref().unwrap_or("");
        let photo_url = input.photo_url.as_deref().unwrap_or("");

        crate::Db::query_as::<User>(
            r#"
            INSERT INTO users (provider, account_id, email, display_name, photo_url, updated_at, id, created_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $6)
            ON CONFLICT (email) DO UPDATE SET
                provider = COALESCE(users.provider, EXCLUDED.provider),
                account_id = COALESCE(users.account_id, EXCLUDED.account_id),
                display_name = CASE WHEN EXCLUDED.display_name <> '' THEN EXCLUDED.display_name ELSE users.display_name END,
                photo_url = CASE WHEN EXCLUDED.photo_url <> '' THEN EXCLUDED.photo_url ELSE users.photo_url END,
                updated_at = EXCLUDED.updated_at
            WHERE users.deleted_at IS NULL
            RETURNING *
            "#,
        )
        .bind(input.provider.clone())
        .bind(input.account_id.clone())
        .bind(input.email.clone())
        .bind(display_name.to_owned())
        .bind(photo_url.to_owned())
        .bind(chrono::Utc::now())
        .bind(Uuid::now_v7())
        .fetch_one(self.pool)
        .await
    }

    /// Stores a bcrypt hash of the password (portable with megh-go).
    pub async fn set_password(&self, user_id: Uuid, password: &str) -> Result<(), PasswordError> {
        let hash = bcrypt::hash(password, bcrypt::DEFAULT_COST)?;
        let updated = crate::Db::query("UPDATE users SET password_hash = $2, updated_at = $3 WHERE id = $1 AND deleted_at IS NULL")
            .bind(user_id)
            .bind(hash)
            .bind(chrono::Utc::now())
            .execute(self.pool)
            .await?;
        (updated.rows_affected() > 0)
            .then_some(())
            .ok_or(PasswordError::UserNotFound)
    }

    /// The user with that email if the password matches, otherwise the reason it does not. megh-go stores an
    /// unset password as an empty string, which counts as no password.
    pub async fn verify_password(
        &self,
        email: &str,
        password: &str,
    ) -> Result<User, PasswordError> {
        let stored: Option<Option<String>> = crate::Db::query_scalar(
            "SELECT password_hash FROM users WHERE email = $1 AND deleted_at IS NULL",
        )
        .postgres("SELECT password_hash FROM users WHERE email = $1::citext AND deleted_at IS NULL")
        .bind(email.to_owned())
        .fetch_optional(self.pool)
        .await?;
        let hash = stored
            .as_ref()
            .and_then(|hash| hash.as_deref())
            .filter(|hash| !hash.is_empty());
        let matches = bcrypt::verify(password, hash.unwrap_or(DUMMY_HASH.as_str()))?;
        match (stored.is_some(), hash, matches) {
            (false, ..) => Err(PasswordError::UserNotFound),
            (_, None, _) => Err(PasswordError::NoPassword),
            (_, _, false) => Err(PasswordError::WrongPassword),
            _ => self
                .find_by_email(email)
                .await?
                .ok_or(PasswordError::UserNotFound),
        }
    }

    /// A machine in `tenant_id` holding `grants`: a user (the client id as account id and email, the bcrypt of the secret
    /// as password) and its membership (no role), in one statement. As for any member, the grants must include
    /// `tenants:read:{tenant_id}` for the `authorizer` to let its token into the tenant's routes.
    pub async fn register_machine(
        &self,
        tenant_id: Uuid,
        name: &str,
        grants: Vec<String>,
    ) -> Result<Registered, PasswordError> {
        let client_id = Uuid::now_v7().to_string();
        let secret = oauth2::CsrfToken::new_random_len(32).secret().clone();
        let (user_id, now) = (Uuid::now_v7(), chrono::Utc::now());
        let mut transaction = self.pool.begin().await?;
        crate::Db::query(
            "INSERT INTO users (provider, account_id, email, display_name, password_hash, updated_at, id, created_at)
             VALUES ($1, $2, $2, $3, $4, $5, $6, $5)",
        )
        .bind(MACHINE.to_owned())
        .bind(client_id.clone())
        .bind(name.to_owned())
        .bind(bcrypt::hash(&secret, bcrypt::DEFAULT_COST)?)
        .bind(now)
        .bind(user_id)
        .execute(&mut transaction)
        .await?;
        let member: crate::tenant::Member = crate::Db::query_as(
            "INSERT INTO tenant_members (tenant_id, user_id, grants, id, joined_at) VALUES ($1, $2, $3, $4, $5) RETURNING *",
        )
        .bind(tenant_id)
        .bind(user_id)
        .bind(serde_json::json!(grants).to_string())
        .bind(Uuid::now_v7())
        .bind(now)
        .fetch_one(&mut transaction)
        .await?;
        transaction.commit().await?;
        let added = crate::tenant::Change::MemberAdded(member);
        crate::tenant::lifecycle::notify(self.lifecycle, self.pool, added)
            .await
            .map_err(PasswordError::Lifecycle)?;
        Ok(Registered { client_id, secret })
    }

    /// The tenant's machine member named `name`, registered with `grants` when the tenant has none of that name. An
    /// app signs its own calls as it with `JwtSession::issue`; the secret of a machine made here is never used.
    pub async fn machine(
        &self,
        tenant_id: Uuid,
        name: &str,
        grants: Vec<String>,
    ) -> Result<crate::tenant::Member, PasswordError> {
        match self.named_machine(tenant_id, name).await? {
            Some(member) => Ok(member),
            None => {
                self.register_machine(tenant_id, name, grants).await?;
                self.named_machine(tenant_id, name)
                    .await?
                    .ok_or(PasswordError::UserNotFound)
            }
        }
    }

    async fn named_machine(
        &self,
        tenant_id: Uuid,
        name: &str,
    ) -> Result<Option<crate::tenant::Member>, sqlx::Error> {
        crate::Db::query_as(
            "SELECT m.* FROM tenant_members m JOIN users u ON u.id = m.user_id
             WHERE m.tenant_id = $1 AND u.provider = $2 AND u.display_name = $3 AND u.deleted_at IS NULL
             ORDER BY m.joined_at LIMIT 1",
        )
        .bind(tenant_id)
        .bind(MACHINE.to_owned())
        .bind(name.to_owned())
        .fetch_optional(self.pool)
        .await
    }

    /// Updates display name and photo URL for an existing user.
    pub async fn update_profile(
        &self,
        id: Uuid,
        display_name: &str,
        photo_url: &str,
    ) -> Result<User, sqlx::Error> {
        crate::Db::query_as::<User>(
            r#"
            UPDATE users
            SET display_name = $2, photo_url = $3, updated_at = $4
            WHERE id = $1 AND deleted_at IS NULL
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(display_name.to_owned())
        .bind(photo_url.to_owned())
        .bind(chrono::Utc::now())
        .fetch_one(self.pool)
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_user_serialization() {
        let id = Uuid::parse_str("a0000000-0000-0000-0000-000000000001").unwrap();
        let user: User = serde_json::from_value(serde_json::json!({
            "id": id, "account_id": "1234", "provider": "google", "email": "abirbasak@gmail.com",
            "display_name": "Abir Basak", "photo_url": "https://photo.example.com/avatar.png",
        }))
        .unwrap();

        assert_eq!(user.id, id);
        assert_eq!(user.provider.as_deref(), Some("google"));
        assert_eq!(user.email, "abirbasak@gmail.com");

        let json = serde_json::to_string(&user).unwrap();
        assert!(json.contains("abirbasak@gmail.com"));
        assert!(!json.contains(r#""data":{"#));
        assert_eq!(user, serde_json::from_str::<User>(&json).unwrap());
    }

    #[test]
    fn test_upsert_input_serialization() {
        let input = UpsertUserInput {
            provider: "google".to_string(),
            account_id: "1234".to_string(),
            email: "test@example.com".to_string(),
            display_name: Some("Test User".to_string()),
            photo_url: None,
        };

        let json = serde_json::to_string(&input).unwrap();
        assert!(json.contains("test@example.com"));
        assert!(json.contains("Test User"));
    }
}
