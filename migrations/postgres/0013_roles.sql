-- Tenant roles (docs/TPD-grants.md): each a set of grants the tenant gives; a member or client holds its role's grants
-- and its own.
CREATE TABLE IF NOT EXISTS tenant_roles (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    grants TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (tenant_id, name)
);
ALTER TABLE clients ADD COLUMN IF NOT EXISTS grants TEXT;
