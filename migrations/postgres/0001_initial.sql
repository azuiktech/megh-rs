-- megh's tables. Idempotent: every statement runs again on each start.
CREATE EXTENSION IF NOT EXISTS pgcrypto;
-- Emails compare without case (`citext`); a text parameter is cast to citext where an email is looked up.
CREATE EXTENSION IF NOT EXISTS citext;
CREATE EXTENSION IF NOT EXISTS btree_gist;

-- Users and their sessions.
CREATE TABLE IF NOT EXISTS users (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    email CITEXT NOT NULL,
    display_name VARCHAR(255) NOT NULL DEFAULT '',
    photo_url VARCHAR(1024) NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    account_id TEXT,
    provider TEXT,
    password_hash TEXT,
    deleted_at TIMESTAMPTZ,
    CONSTRAINT uq_users_email UNIQUE (email)
);
CREATE INDEX IF NOT EXISTS idx_users_email ON users (email);
CREATE UNIQUE INDEX IF NOT EXISTS idx_users_account ON users (account_id, provider);

CREATE TABLE IF NOT EXISTS sessions (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    user_id UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    token_hash VARCHAR(64) NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    user_agent VARCHAR(512) NOT NULL DEFAULT '',
    ip_address VARCHAR(45) NOT NULL DEFAULT '',
    metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_sessions_token_hash UNIQUE (token_hash)
);
CREATE INDEX IF NOT EXISTS idx_sessions_user_id ON sessions (user_id);
CREATE INDEX IF NOT EXISTS idx_sessions_token_hash ON sessions (token_hash);
CREATE INDEX IF NOT EXISTS idx_sessions_expires_at ON sessions (expires_at);

-- Row-change auditing as in megh-go: the shared audit_entries table (same columns and indexes as its GORM
-- AutoMigrate creates) and the functions that record and install it.
CREATE TABLE IF NOT EXISTS audit_entries (
    id UUID PRIMARY KEY,
    table_name TEXT NOT NULL,
    record_id TEXT NOT NULL,
    action TEXT NOT NULL,
    actor_id TEXT,
    old_data TEXT,
    new_data TEXT,
    created_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS idx_audit_entries_target_table ON audit_entries (table_name);
CREATE INDEX IF NOT EXISTS idx_audit_entries_record_id ON audit_entries (record_id);
CREATE INDEX IF NOT EXISTS idx_audit_entries_actor_id ON audit_entries (actor_id);
CREATE INDEX IF NOT EXISTS idx_audit_entries_created_at ON audit_entries (created_at);

-- The trigger function shared by every audited table. Arguments: the audit table and the key column.
-- The actor is the transaction-local setting megh.actor_id (empty or unset means none).
CREATE OR REPLACE FUNCTION megh_audit() RETURNS TRIGGER AS $$
DECLARE
    changed JSONB := to_jsonb(CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END);
BEGIN
    EXECUTE format(
        'INSERT INTO %I (id, table_name, record_id, action, actor_id, old_data, new_data, created_at)
         VALUES (uuidv7(), $1, $2, $3, NULLIF(current_setting(''megh.actor_id'', true), ''''), $4, $5, clock_timestamp())',
        TG_ARGV[0]
    ) USING
        TG_TABLE_NAME,
        changed ->> TG_ARGV[1],
        TG_OP,
        CASE WHEN TG_OP = 'INSERT' THEN NULL ELSE to_jsonb(OLD)::text END,
        CASE WHEN TG_OP = 'DELETE' THEN NULL ELSE to_jsonb(NEW)::text END;
    RETURN CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
END;
$$ LANGUAGE plpgsql;

-- Creates the audit table (shaped like audit_entries) and the trigger, each only when missing. Every name is quoted.
CREATE OR REPLACE FUNCTION megh_audit_install(target TEXT, audit_table TEXT, trigger_name TEXT, key TEXT) RETURNS VOID AS $$
BEGIN
    IF to_regclass(format('%I', audit_table)) IS NULL THEN
        EXECUTE format('CREATE TABLE %I (LIKE audit_entries INCLUDING ALL)', audit_table);
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_trigger WHERE tgname = trigger_name AND tgrelid = to_regclass(format('%I', target))) THEN
        EXECUTE format(
            'CREATE TRIGGER %I AFTER INSERT OR UPDATE OR DELETE ON %I FOR EACH ROW EXECUTE FUNCTION megh_audit(%L, %L)',
            trigger_name, target, audit_table, key
        );
    END IF;
END;
$$ LANGUAGE plpgsql;

-- The changes recorded for one row, oldest first.
CREATE OR REPLACE FUNCTION megh_audit_history(audit_table TEXT, target TEXT, record TEXT) RETURNS SETOF audit_entries AS $$
BEGIN
    RETURN QUERY EXECUTE format('SELECT * FROM %I WHERE table_name = $1 AND record_id = $2 ORDER BY created_at', audit_table)
        USING target, record;
END;
$$ LANGUAGE plpgsql;

-- Tenants: the partition every other row belongs to, with its members, invitations, auto-join domains and roles.
CREATE TABLE IF NOT EXISTS tenants (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    name TEXT,
    description TEXT DEFAULT '',
    email TEXT,
    home_phone TEXT,
    work_phone TEXT,
    mobile_phone TEXT,
    address JSONB,
    timezone TEXT NOT NULL DEFAULT 'UTC',
    -- Which client fields name one client for the model tools: field sets tried in order; NULL is the default.
    client_identity JSONB,
    sub_status TEXT DEFAULT 'trialing',
    trial_ends_at TIMESTAMPTZ,
    plan_id UUID,
    created_by UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS tenant_members (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    user_id UUID NOT NULL,
    role TEXT,
    grants TEXT,
    joined_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    invited_by UUID,
    UNIQUE (tenant_id, user_id)
);
CREATE INDEX IF NOT EXISTS idx_tenant_members_user_id ON tenant_members (user_id);
CREATE INDEX IF NOT EXISTS idx_tenant_members_tenant_id ON tenant_members (tenant_id);

CREATE TABLE IF NOT EXISTS tenant_invites (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    tenant_id UUID,
    email TEXT,
    token_hash TEXT,
    status TEXT DEFAULT 'pending',
    invited_by UUID,
    expires_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    accepted_at TIMESTAMPTZ
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_tenant_invites_token_hash ON tenant_invites (token_hash);

CREATE TABLE IF NOT EXISTS tenant_configs (
    tenant_id UUID PRIMARY KEY,
    auto_join_domains TEXT
);

-- Each role a set of grants the tenant gives; a member or client holds its role's grants and its own.
CREATE TABLE IF NOT EXISTS tenant_roles (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    grants TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (tenant_id, name)
);

-- A tenant's connections: known providers connected by OAuth, and generic sites by URL with a bearer token, an API key
-- or OAuth. A generic connection's account_id is its own id, so tenants connecting the same URL keep their own.
-- `oauth` is a site connected by OAuth: the client megh registered as and its tokens, encrypted like the tokens.
-- `spec_url` is the connection's OpenAPI document, which describes the REST API at its url.
CREATE TABLE IF NOT EXISTS connected_accounts (
    account_id TEXT NOT NULL,
    provider TEXT NOT NULL,
    email CITEXT,
    access_token TEXT NOT NULL,
    refresh_token TEXT,
    token_type TEXT DEFAULT 'Bearer',
    expiry TIMESTAMPTZ,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW(),
    disconnected_at TIMESTAMPTZ,
    deleted_at TIMESTAMPTZ,
    id UUID NOT NULL DEFAULT uuidv7(),
    tenant_id UUID REFERENCES tenants (id) ON DELETE CASCADE,
    url TEXT,
    icon_url TEXT,
    auth TEXT CHECK (auth IN ('oauth', 'bearer', 'api_key')),
    key_header TEXT,
    oauth TEXT,
    spec_url TEXT,
    PRIMARY KEY (account_id, provider)
);
CREATE INDEX IF NOT EXISTS idx_connected_accounts_email ON connected_accounts (email);
CREATE UNIQUE INDEX IF NOT EXISTS idx_connected_accounts_id ON connected_accounts (id);
CREATE INDEX IF NOT EXISTS idx_connected_accounts_tenant ON connected_accounts (tenant_id) WHERE deleted_at IS NULL;

-- Booking: resources (rooms, chairs, seats, pods), providers (the people an appointment is with), clients (who books:
-- a person, or a pet; a supplier is a client with a role), services, schedules (open time), blockouts (blocked time),
-- appointments and the places they take. One tenant's rows, keyed by (tenant_id, id).
CREATE TABLE IF NOT EXISTS resources (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    role TEXT,
    capacity INT NOT NULL DEFAULT 1 CHECK (capacity >= 1),
    waitlist INT NOT NULL DEFAULT 0 CHECK (waitlist >= 0),
    attributes JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id)
);

CREATE TABLE IF NOT EXISTS providers (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    first_name TEXT NOT NULL,
    last_name TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    role TEXT,
    email TEXT,
    home_phone TEXT,
    work_phone TEXT,
    mobile_phone TEXT,
    capacity INT NOT NULL DEFAULT 1 CHECK (capacity >= 1),
    waitlist INT NOT NULL DEFAULT 0 CHECK (waitlist >= 0),
    attributes JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id)
);

-- A guest whose chat moved to the client it turned out to be is soft-deleted with that client's id in `moved_to`, so
-- the browser that was the guest is answered as the client.
CREATE TABLE IF NOT EXISTS clients (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    first_name TEXT NOT NULL,
    last_name TEXT NOT NULL,
    name TEXT NOT NULL,
    email TEXT,
    home_phone TEXT,
    work_phone TEXT,
    mobile_phone TEXT,
    gender TEXT NOT NULL DEFAULT 'unknown' CHECK (gender IN ('male', 'female', 'other', 'unknown')),
    birth_date DATE,
    address JSONB,
    attributes JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    role TEXT,
    moved_to UUID,
    grants TEXT,
    PRIMARY KEY (tenant_id, id)
);

-- Setup and cleanup take only the room; the steps take the client and their provider groups.
CREATE TABLE IF NOT EXISTS services (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    setup JSONB NOT NULL DEFAULT '"P0D"',
    cleanup JSONB NOT NULL DEFAULT '"P0D"',
    steps JSONB NOT NULL,
    attributes JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    unit TEXT NOT NULL DEFAULT 'session',
    price BIGINT NOT NULL DEFAULT 0,
    currency TEXT NOT NULL DEFAULT 'USD' CHECK (char_length(currency) = 3),
    PRIMARY KEY (tenant_id, id)
);

-- A schedule or a blockout is a recurrence and the window of each day it gives.
CREATE TABLE IF NOT EXISTS schedules (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    name TEXT NOT NULL,
    provider_id UUID,
    resource_id UUID,
    service_ids UUID[] NOT NULL DEFAULT '{}',
    recurrence JSONB NOT NULL,
    starts_at TIME NOT NULL,
    ends_at TIME NOT NULL,
    attributes JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, provider_id) REFERENCES providers (tenant_id, id),
    FOREIGN KEY (tenant_id, resource_id) REFERENCES resources (tenant_id, id)
);

CREATE TABLE IF NOT EXISTS blockouts (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    name TEXT NOT NULL,
    provider_id UUID,
    resource_id UUID,
    service_ids UUID[] NOT NULL DEFAULT '{}',
    recurrence JSONB NOT NULL,
    starts_at TIME NOT NULL,
    ends_at TIME NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    attributes JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, provider_id) REFERENCES providers (tenant_id, id),
    FOREIGN KEY (tenant_id, resource_id) REFERENCES resources (tenant_id, id)
);

-- One client, one service, one room and zero or more providers for the client's time, and the products it uses.
CREATE TABLE IF NOT EXISTS appointments (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    client_id UUID NOT NULL,
    service_id UUID NOT NULL,
    resource_id UUID NOT NULL,
    provider_ids UUID[] NOT NULL DEFAULT '{}',
    starts_at TIMESTAMPTZ NOT NULL,
    ends_at TIMESTAMPTZ NOT NULL CHECK (ends_at > starts_at),
    status TEXT NOT NULL CHECK (status IN ('waitlist', 'booked', 'confirmed', 'completed', 'cancelled')),
    note TEXT NOT NULL DEFAULT '',
    payment JSONB NOT NULL,
    booked_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    attributes JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    products JSONB NOT NULL DEFAULT '[]',
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, client_id) REFERENCES clients (tenant_id, id),
    FOREIGN KEY (tenant_id, service_id) REFERENCES services (tenant_id, id),
    FOREIGN KEY (tenant_id, resource_id) REFERENCES resources (tenant_id, id)
);

-- Places taken, one row per place: a room, provider or client during a time, by an appointment or a hold
-- (owner). Capacity left is a participant's capacity minus the most rows overlapping at once; `waitlist` rows
-- count against its waitlist instead. A hold's rows expire; cancel and release delete an owner's rows.
CREATE TABLE IF NOT EXISTS reservations (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    owner_id UUID NOT NULL,
    participant_id UUID NOT NULL,
    during TSTZRANGE NOT NULL,
    waitlist BOOLEAN NOT NULL,
    expires_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id)
);
CREATE INDEX IF NOT EXISTS reservations_taken ON reservations USING gist (tenant_id, participant_id, during);
CREATE INDEX IF NOT EXISTS reservations_owner ON reservations (tenant_id, owner_id);

-- Products sold with services. A product belongs to one tenant, its owner; the SKU is unique per owner. Its id alone
-- is unique too, so a stock of another tenant can name it.
CREATE TABLE IF NOT EXISTS products (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL UNIQUE,
    sku TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    unit TEXT NOT NULL,
    price BIGINT NOT NULL,
    currency TEXT NOT NULL CHECK (char_length(currency) = 3),
    attributes JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id)
);
CREATE UNIQUE INDEX IF NOT EXISTS products_sku ON products (tenant_id, sku) WHERE deleted_at IS NULL;

-- The price ledger: a row each time a product or service is created or its price or currency changes.
CREATE TABLE IF NOT EXISTS prices (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    item_id UUID NOT NULL,
    item_kind TEXT NOT NULL CHECK (item_kind IN ('product', 'service')),
    price BIGINT NOT NULL,
    currency TEXT NOT NULL CHECK (char_length(currency) = 3),
    effective_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id)
);
CREATE INDEX IF NOT EXISTS prices_item ON prices (tenant_id, item_id, effective_at) WHERE deleted_at IS NULL;

-- One row per tenant and product it holds.
CREATE TABLE IF NOT EXISTS stocks (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    product_id UUID NOT NULL REFERENCES products (id),
    on_hand NUMERIC NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, product_id)
);

-- Billing: the plans a tenant subscribes to, and its invoicing (docs/TPD-billing.md section 6): taxes, trades,
-- trade lines, payments and the counters behind their ids, one tenant's rows keyed by (tenant_id, id).
CREATE TABLE IF NOT EXISTS plans (
    id UUID PRIMARY KEY,
    sku TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    features TEXT,
    limits TEXT,
    metadata TEXT,
    active BOOLEAN DEFAULT TRUE,
    created_at TIMESTAMPTZ,
    deleted_at TIMESTAMPTZ
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_plans_sku ON plans (sku);

CREATE TABLE IF NOT EXISTS plan_prices (
    id UUID PRIMARY KEY,
    plan_id UUID NOT NULL REFERENCES plans (id),
    sku TEXT NOT NULL,
    "interval" TEXT NOT NULL,
    currency VARCHAR(3),
    base_price BIGINT NOT NULL,
    per_seat_price BIGINT DEFAULT 0,
    included_seats BIGINT DEFAULT 1,
    trial_duration BIGINT,
    metadata TEXT,
    active BOOLEAN DEFAULT TRUE,
    deleted_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS idx_plan_prices_plan_id ON plan_prices (plan_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_plan_prices_sku ON plan_prices (sku);

CREATE TABLE IF NOT EXISTS add_ons (
    id UUID PRIMARY KEY,
    sku TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    type TEXT NOT NULL,
    price BIGINT NOT NULL,
    currency VARCHAR(3),
    "interval" TEXT,
    unit TEXT DEFAULT 'unit',
    metadata TEXT,
    active BOOLEAN DEFAULT TRUE,
    deleted_at TIMESTAMPTZ
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_add_ons_sku ON add_ons (sku);

CREATE TABLE IF NOT EXISTS plan_add_ons (
    plan_id UUID NOT NULL REFERENCES plans (id),
    add_on_id UUID NOT NULL,
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (plan_id, add_on_id)
);

CREATE TABLE IF NOT EXISTS subscriptions (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    plan_id UUID NOT NULL,
    price_id UUID NOT NULL,
    status TEXT NOT NULL,
    seats BIGINT DEFAULT 1,
    current_period_start TIMESTAMPTZ,
    current_period_end TIMESTAMPTZ,
    trial_ends_at TIMESTAMPTZ,
    cancel_at_period_end BOOLEAN DEFAULT FALSE,
    external_id TEXT,
    metadata TEXT,
    created_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ,
    deleted_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS idx_subscriptions_external_id ON subscriptions (external_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_subscriptions_tenant_id ON subscriptions (tenant_id);

CREATE TABLE IF NOT EXISTS subscription_items (
    id UUID PRIMARY KEY,
    subscription_id UUID NOT NULL REFERENCES subscriptions (id),
    add_on_id UUID NOT NULL,
    quantity BIGINT DEFAULT 1,
    metadata TEXT,
    deleted_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS idx_subscription_items_subscription_id ON subscription_items (subscription_id);

CREATE TABLE IF NOT EXISTS billing_taxes (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    name TEXT NOT NULL,
    rate NUMERIC NOT NULL CHECK (rate BETWEEN 0 AND 100),
    description TEXT NOT NULL DEFAULT '',
    attributes JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id)
);

-- A trade between a buyer and a seller, one of them the tenant and the other a client of the tenant or a tenant. Its
-- stage moves from RFQ to receipt while its id and number stay. A line names a product, a service and its
-- appointment, or neither.
CREATE TABLE IF NOT EXISTS billing_trades (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    stage TEXT NOT NULL DEFAULT 'invoice' CHECK (stage IN ('rfq', 'quote', 'order', 'invoice', 'receipt')),
    status TEXT NOT NULL CHECK (status IN ('draft', 'sent', 'declined', 'expired', 'void')),
    sent_by TEXT CHECK (sent_by IN ('buyer', 'seller')),
    buyer_id UUID NOT NULL,
    buyer_kind TEXT NOT NULL CHECK (buyer_kind IN ('client', 'tenant')),
    seller_id UUID NOT NULL,
    seller_kind TEXT NOT NULL CHECK (seller_kind IN ('client', 'tenant')),
    number TEXT,
    draft_number TEXT,
    date DATE NOT NULL,
    due_date DATE NOT NULL,
    currency TEXT NOT NULL CHECK (char_length(currency) = 3),
    bill_to JSONB,
    comments TEXT NOT NULL DEFAULT '',
    sub_total BIGINT NOT NULL DEFAULT 0,
    tax_total BIGINT NOT NULL DEFAULT 0,
    total BIGINT NOT NULL DEFAULT 0,
    amount_paid BIGINT NOT NULL DEFAULT 0,
    balance_due BIGINT NOT NULL DEFAULT 0,
    attributes JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    reference TEXT NOT NULL DEFAULT '',
    delivery_date DATE,
    deliver_to JSONB,
    PRIMARY KEY (tenant_id, id)
);
CREATE UNIQUE INDEX IF NOT EXISTS billing_trades_number ON billing_trades (tenant_id, number) WHERE number IS NOT NULL AND deleted_at IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS billing_trades_draft_number ON billing_trades (tenant_id, draft_number) WHERE draft_number IS NOT NULL AND deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS billing_trades_owed ON billing_trades (tenant_id, due_date) WHERE stage = 'invoice' AND status = 'sent' AND balance_due > 0 AND deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS billing_trades_buyer ON billing_trades (buyer_kind, buyer_id, due_date) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS billing_trades_seller ON billing_trades (seller_kind, seller_id, due_date) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS billing_trades_reference ON billing_trades (tenant_id, reference) WHERE reference <> '' AND deleted_at IS NULL;

CREATE TABLE IF NOT EXISTS billing_trade_lines (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    trade_id UUID NOT NULL,
    position INT NOT NULL,
    product_id UUID,
    service_id UUID,
    appointment_id UUID,
    description TEXT NOT NULL,
    quantity NUMERIC NOT NULL CHECK (quantity >= 0),
    unit_price BIGINT,
    discount NUMERIC NOT NULL DEFAULT 0 CHECK (discount BETWEEN 0 AND 100),
    tax_ids UUID[] NOT NULL DEFAULT '{}',
    sub_total BIGINT NOT NULL DEFAULT 0,
    total BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, trade_id) REFERENCES billing_trades (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, service_id) REFERENCES services (tenant_id, id),
    FOREIGN KEY (tenant_id, appointment_id) REFERENCES appointments (tenant_id, id),
    CHECK (num_nonnulls(product_id, service_id) <= 1)
);
CREATE INDEX IF NOT EXISTS billing_trade_lines_trade ON billing_trade_lines (tenant_id, trade_id, position) WHERE deleted_at IS NULL;
-- The history of trades and their lines: every state each has been in, with the same columns and a history_id of its
-- own (a UUID v7, so in the order written). A ledger: rows are added by the changes themselves and never changed or
-- deleted, and nothing references the trade, so the history outlives it.
CREATE TABLE IF NOT EXISTS billing_trade_history (
    history_id UUID NOT NULL,
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    stage TEXT NOT NULL,
    status TEXT NOT NULL,
    sent_by TEXT,
    buyer_id UUID NOT NULL,
    buyer_kind TEXT NOT NULL,
    seller_id UUID NOT NULL,
    seller_kind TEXT NOT NULL,
    number TEXT,
    draft_number TEXT,
    date DATE NOT NULL,
    due_date DATE NOT NULL,
    currency TEXT NOT NULL,
    bill_to JSONB,
    comments TEXT NOT NULL,
    sub_total BIGINT NOT NULL,
    tax_total BIGINT NOT NULL,
    total BIGINT NOT NULL,
    amount_paid BIGINT NOT NULL,
    balance_due BIGINT NOT NULL,
    attributes JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL,
    deleted_at TIMESTAMPTZ,
    reference TEXT NOT NULL,
    delivery_date DATE,
    deliver_to JSONB,
    PRIMARY KEY (tenant_id, history_id)
);
CREATE INDEX IF NOT EXISTS billing_trade_history_trade ON billing_trade_history (tenant_id, id, history_id);
CREATE TABLE IF NOT EXISTS billing_trade_line_history (
    history_id UUID NOT NULL,
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    trade_id UUID NOT NULL,
    position INT NOT NULL,
    product_id UUID,
    service_id UUID,
    appointment_id UUID,
    description TEXT NOT NULL,
    quantity NUMERIC NOT NULL,
    unit_price BIGINT,
    discount NUMERIC NOT NULL,
    tax_ids UUID[] NOT NULL,
    sub_total BIGINT NOT NULL,
    total BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL,
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, history_id)
);
CREATE INDEX IF NOT EXISTS billing_trade_line_history_trade ON billing_trade_line_history (tenant_id, trade_id, history_id);
CREATE OR REPLACE FUNCTION megh_ledger_unchanged() RETURNS TRIGGER AS $$
BEGIN
    RAISE EXCEPTION 'the history of % is not changed', TG_TABLE_NAME;
END;
$$ LANGUAGE plpgsql;
CREATE OR REPLACE TRIGGER billing_trade_history_unchanged BEFORE UPDATE OR DELETE ON billing_trade_history
    FOR EACH ROW EXECUTE FUNCTION megh_ledger_unchanged();
CREATE OR REPLACE TRIGGER billing_trade_line_history_unchanged BEFORE UPDATE OR DELETE ON billing_trade_line_history
    FOR EACH ROW EXECUTE FUNCTION megh_ledger_unchanged();

-- One payment pays one trade; a refund is kept on the payment.
CREATE TABLE IF NOT EXISTS billing_payments (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    trade_id UUID NOT NULL,
    number TEXT,
    date DATE NOT NULL,
    amount BIGINT NOT NULL CHECK (amount > 0),
    method TEXT NOT NULL CHECK (method IN ('cash', 'cheque', 'card', 'bank_transfer', 'other')),
    status TEXT NOT NULL CHECK (status IN ('processing', 'succeeded', 'failed', 'void')),
    refunded BIGINT NOT NULL DEFAULT 0,
    attributes JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, trade_id) REFERENCES billing_trades (tenant_id, id) ON DELETE CASCADE,
    CHECK (refunded >= 0 AND refunded <= amount)
);
CREATE UNIQUE INDEX IF NOT EXISTS billing_payments_number ON billing_payments (tenant_id, number) WHERE number IS NOT NULL AND deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS billing_payments_trade ON billing_payments (tenant_id, trade_id) WHERE deleted_at IS NULL;

-- The running count behind the ids of trades and payments: one row per tenant, kind of document and scope (the date
-- part of the id, so a new year starts again at 1). `next` is the next number plus one, as the first one given is 1.
CREATE TABLE IF NOT EXISTS billing_counters (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    document TEXT NOT NULL CHECK (document IN ('trade', 'payment', 'draft')),
    scope TEXT NOT NULL,
    next BIGINT NOT NULL CHECK (next >= 2),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, document, scope)
);

-- Messaging (docs/TPD-messaging.md): what a client and a member of the tenant say to each other, stored before it is
-- published on the broker so a reconnecting browser catches up from here; each side's emoji on a message, and the
-- message of the same pair a message answers.
CREATE TABLE IF NOT EXISTS messages (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    client_id UUID NOT NULL,
    member_id UUID NOT NULL,
    sender TEXT NOT NULL CHECK (sender IN ('client', 'member')),
    body JSONB NOT NULL,
    read_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    reactions JSONB NOT NULL DEFAULT '[]',
    reply_to UUID,
    avatar JSONB,
    time TEXT,
    mark TEXT,
    mark_read TEXT,
    metadata JSONB NOT NULL DEFAULT '{}',
    PRIMARY KEY (tenant_id, id)
);
CREATE INDEX IF NOT EXISTS messages_pair ON messages (tenant_id, client_id, member_id, id);
CREATE INDEX IF NOT EXISTS messages_member ON messages (tenant_id, member_id, id);

-- Files a client and a member of the tenant send each other, read back by the pair's client in the browser and by the
-- member's code.
CREATE TABLE IF NOT EXISTS attachments (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id UUID NOT NULL,
    client_id UUID NOT NULL,
    member_id UUID NOT NULL,
    name TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    bytes BYTEA NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id)
);
