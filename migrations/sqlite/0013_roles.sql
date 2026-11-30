-- Tenant roles (SQLite; migrations/postgres/0013_roles.sql). clients.grants is in clients (0004).
CREATE TABLE IF NOT EXISTS tenant_roles (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    grants TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (tenant_id, name)
);
