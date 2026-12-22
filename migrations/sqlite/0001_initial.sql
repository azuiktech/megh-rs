-- megh's tables (SQLite; migrations/postgres/0001_initial.sql). Idempotent: every statement runs again on each start.
-- A uuid is a 16-byte BLOB, as sqlx writes it; a new id is a v7 made here. A time is RFC 3339 text, as sqlx writes it.
-- An email compares without case (COLLATE NOCASE). A NULL written to a column with a default is that default, as
-- `SET column = DEFAULT` is on PostgreSQL (NOT NULL ON CONFLICT REPLACE).
CREATE TABLE IF NOT EXISTS users (
    id BLOB PRIMARY KEY DEFAULT (unhex(printf('%012x', CAST(unixepoch('subsec') * 1000 AS INTEGER)) || '7' || substr(hex(randomblob(2)), 2, 3) || substr('89ab', 1 + abs(random()) % 4, 1) || substr(hex(randomblob(2)), 2, 3) || hex(randomblob(6)))),
    email TEXT NOT NULL COLLATE NOCASE,
    display_name TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    photo_url TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    account_id TEXT,
    provider TEXT,
    password_hash TEXT,
    deleted_at TEXT,
    CONSTRAINT uq_users_email UNIQUE (email)
);
CREATE INDEX IF NOT EXISTS idx_users_email ON users (email);
CREATE UNIQUE INDEX IF NOT EXISTS idx_users_account ON users (account_id, provider);

CREATE TABLE IF NOT EXISTS connected_accounts (
    account_id TEXT NOT NULL,
    provider TEXT NOT NULL,
    email TEXT COLLATE NOCASE,
    access_token TEXT NOT NULL,
    refresh_token TEXT,
    token_type TEXT DEFAULT 'Bearer',
    expiry TEXT,
    created_at TEXT DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    disconnected_at TEXT,
    deleted_at TEXT,
    id BLOB NOT NULL ON CONFLICT REPLACE DEFAULT (unhex(printf('%012x', CAST(unixepoch('subsec') * 1000 AS INTEGER)) || '7' || substr(hex(randomblob(2)), 2, 3) || substr('89ab', 1 + abs(random()) % 4, 1) || substr(hex(randomblob(2)), 2, 3) || hex(randomblob(6)))),
    tenant_id BLOB REFERENCES tenants (id) ON DELETE CASCADE,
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

CREATE TABLE IF NOT EXISTS sessions (
    id BLOB PRIMARY KEY DEFAULT (unhex(printf('%012x', CAST(unixepoch('subsec') * 1000 AS INTEGER)) || '7' || substr(hex(randomblob(2)), 2, 3) || substr('89ab', 1 + abs(random()) % 4, 1) || substr(hex(randomblob(2)), 2, 3) || hex(randomblob(6)))),
    user_id BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    user_agent TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    ip_address TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    metadata TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '{}',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    CONSTRAINT uq_sessions_token_hash UNIQUE (token_hash)
);
CREATE INDEX IF NOT EXISTS idx_sessions_user_id ON sessions (user_id);
CREATE INDEX IF NOT EXISTS idx_sessions_token_hash ON sessions (token_hash);
CREATE INDEX IF NOT EXISTS idx_sessions_expires_at ON sessions (expires_at);

-- The shared audit table. megh writes it from the change's transaction; the PostgreSQL trigger functions have no
-- SQLite counterpart and are not used.
CREATE TABLE IF NOT EXISTS audit_entries (
    id BLOB PRIMARY KEY,
    table_name TEXT NOT NULL,
    record_id TEXT NOT NULL,
    action TEXT NOT NULL,
    actor_id TEXT,
    old_data TEXT,
    new_data TEXT,
    created_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_audit_entries_target_table ON audit_entries (table_name);
CREATE INDEX IF NOT EXISTS idx_audit_entries_record_id ON audit_entries (record_id);
CREATE INDEX IF NOT EXISTS idx_audit_entries_actor_id ON audit_entries (actor_id);
CREATE INDEX IF NOT EXISTS idx_audit_entries_created_at ON audit_entries (created_at);

-- Tenants.
CREATE TABLE IF NOT EXISTS tenants (
    id BLOB PRIMARY KEY DEFAULT (unhex(printf('%012x', CAST(unixepoch('subsec') * 1000 AS INTEGER)) || '7' || substr(hex(randomblob(2)), 2, 3) || substr('89ab', 1 + abs(random()) % 4, 1) || substr(hex(randomblob(2)), 2, 3) || hex(randomblob(6)))),
    name TEXT,
    description TEXT DEFAULT '',
    email TEXT,
    home_phone TEXT,
    work_phone TEXT,
    mobile_phone TEXT,
    address TEXT,
    timezone TEXT NOT NULL ON CONFLICT REPLACE DEFAULT 'UTC',
    -- Which client fields name one client for the model tools: field sets tried in order; NULL is the default.
    client_identity TEXT,
    sub_status TEXT DEFAULT 'trialing',
    trial_ends_at TEXT,
    plan_id BLOB,
    created_by BLOB,
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00'))
);

CREATE TABLE IF NOT EXISTS tenant_members (
    id BLOB PRIMARY KEY DEFAULT (unhex(printf('%012x', CAST(unixepoch('subsec') * 1000 AS INTEGER)) || '7' || substr(hex(randomblob(2)), 2, 3) || substr('89ab', 1 + abs(random()) % 4, 1) || substr(hex(randomblob(2)), 2, 3) || hex(randomblob(6)))),
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    user_id BLOB NOT NULL,
    role TEXT,
    grants TEXT,
    joined_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    invited_by BLOB,
    UNIQUE (tenant_id, user_id)
);
CREATE INDEX IF NOT EXISTS idx_tenant_members_user_id ON tenant_members (user_id);
CREATE INDEX IF NOT EXISTS idx_tenant_members_tenant_id ON tenant_members (tenant_id);

CREATE TABLE IF NOT EXISTS tenant_invites (
    id BLOB PRIMARY KEY DEFAULT (unhex(printf('%012x', CAST(unixepoch('subsec') * 1000 AS INTEGER)) || '7' || substr(hex(randomblob(2)), 2, 3) || substr('89ab', 1 + abs(random()) % 4, 1) || substr(hex(randomblob(2)), 2, 3) || hex(randomblob(6)))),
    tenant_id BLOB,
    email TEXT,
    token_hash TEXT,
    status TEXT DEFAULT 'pending',
    invited_by BLOB,
    expires_at TEXT,
    created_at TEXT DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    accepted_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_tenant_invites_token_hash ON tenant_invites (token_hash);

CREATE TABLE IF NOT EXISTS tenant_configs (
    tenant_id BLOB PRIMARY KEY,
    auto_join_domains TEXT
);

-- Tenant roles.
CREATE TABLE IF NOT EXISTS tenant_roles (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    grants TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (tenant_id, name)
);

-- Booking. A list of uuids is the text of a JSON array; a reservation's time is its start and end, where PostgreSQL
-- keeps a range.
CREATE TABLE IF NOT EXISTS resources (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    role TEXT,
    capacity INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 1 CHECK (capacity >= 1),
    waitlist INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 0 CHECK (waitlist >= 0),
    attributes TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '{}',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    PRIMARY KEY (tenant_id, id)
);

CREATE TABLE IF NOT EXISTS providers (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    first_name TEXT NOT NULL,
    last_name TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    role TEXT,
    email TEXT,
    home_phone TEXT,
    work_phone TEXT,
    mobile_phone TEXT,
    capacity INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 1 CHECK (capacity >= 1),
    waitlist INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 0 CHECK (waitlist >= 0),
    attributes TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '{}',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    PRIMARY KEY (tenant_id, id)
);

CREATE TABLE IF NOT EXISTS clients (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    first_name TEXT NOT NULL,
    last_name TEXT NOT NULL,
    name TEXT NOT NULL,
    email TEXT,
    home_phone TEXT,
    work_phone TEXT,
    mobile_phone TEXT,
    gender TEXT NOT NULL ON CONFLICT REPLACE DEFAULT 'unknown' CHECK (gender IN ('male', 'female', 'other', 'unknown')),
    birth_date TEXT,
    address TEXT,
    attributes TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '{}',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    role TEXT,
    moved_to BLOB,
    grants TEXT,
    PRIMARY KEY (tenant_id, id)
);

CREATE TABLE IF NOT EXISTS services (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    setup TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '"P0D"',
    cleanup TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '"P0D"',
    steps TEXT NOT NULL,
    attributes TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '{}',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    unit TEXT NOT NULL ON CONFLICT REPLACE DEFAULT 'session',
    price INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 0,
    currency TEXT NOT NULL ON CONFLICT REPLACE DEFAULT 'USD' CHECK (length(currency) = 3),
    PRIMARY KEY (tenant_id, id)
);

CREATE TABLE IF NOT EXISTS schedules (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    provider_id BLOB,
    resource_id BLOB,
    service_ids TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '[]',
    recurrence TEXT NOT NULL,
    starts_at TEXT NOT NULL,
    ends_at TEXT NOT NULL,
    attributes TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '{}',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, provider_id) REFERENCES providers (tenant_id, id),
    FOREIGN KEY (tenant_id, resource_id) REFERENCES resources (tenant_id, id)
);

CREATE TABLE IF NOT EXISTS blockouts (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    provider_id BLOB,
    resource_id BLOB,
    service_ids TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '[]',
    recurrence TEXT NOT NULL,
    starts_at TEXT NOT NULL,
    ends_at TEXT NOT NULL,
    reason TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    attributes TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '{}',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, provider_id) REFERENCES providers (tenant_id, id),
    FOREIGN KEY (tenant_id, resource_id) REFERENCES resources (tenant_id, id)
);

CREATE TABLE IF NOT EXISTS appointments (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    client_id BLOB NOT NULL,
    service_id BLOB NOT NULL,
    resource_id BLOB NOT NULL,
    provider_ids TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '[]',
    starts_at TEXT NOT NULL,
    ends_at TEXT NOT NULL CHECK (unixepoch(ends_at, 'subsec') > unixepoch(starts_at, 'subsec')),
    status TEXT NOT NULL CHECK (status IN ('waitlist', 'booked', 'confirmed', 'completed', 'cancelled')),
    note TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    payment TEXT NOT NULL,
    booked_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    attributes TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '{}',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    products TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '[]',
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, client_id) REFERENCES clients (tenant_id, id),
    FOREIGN KEY (tenant_id, service_id) REFERENCES services (tenant_id, id),
    FOREIGN KEY (tenant_id, resource_id) REFERENCES resources (tenant_id, id)
);

CREATE TABLE IF NOT EXISTS reservations (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL ON CONFLICT REPLACE DEFAULT (unhex(printf('%012x', CAST(unixepoch('subsec') * 1000 AS INTEGER)) || '7' || substr(hex(randomblob(2)), 2, 3) || substr('89ab', 1 + abs(random()) % 4, 1) || substr(hex(randomblob(2)), 2, 3) || hex(randomblob(6)))),
    owner_id BLOB NOT NULL,
    participant_id BLOB NOT NULL,
    starts_at TEXT NOT NULL,
    ends_at TEXT NOT NULL,
    waitlist BOOLEAN NOT NULL,
    expires_at TEXT,
    PRIMARY KEY (tenant_id, id)
);
CREATE INDEX IF NOT EXISTS reservations_taken ON reservations (tenant_id, participant_id, starts_at, ends_at);
CREATE INDEX IF NOT EXISTS reservations_owner ON reservations (tenant_id, owner_id);

-- Products, prices and stock.
CREATE TABLE IF NOT EXISTS products (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL UNIQUE,
    sku TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    unit TEXT NOT NULL,
    price INTEGER NOT NULL,
    currency TEXT NOT NULL CHECK (length(currency) = 3),
    attributes TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '{}',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    PRIMARY KEY (tenant_id, id)
);
CREATE UNIQUE INDEX IF NOT EXISTS products_sku ON products (tenant_id, sku) WHERE deleted_at IS NULL;

CREATE TABLE IF NOT EXISTS prices (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    item_id BLOB NOT NULL,
    item_kind TEXT NOT NULL CHECK (item_kind IN ('product', 'service')),
    price INTEGER NOT NULL,
    currency TEXT NOT NULL CHECK (length(currency) = 3),
    effective_at TEXT NOT NULL,
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    PRIMARY KEY (tenant_id, id)
);
CREATE INDEX IF NOT EXISTS prices_item ON prices (tenant_id, item_id, effective_at) WHERE deleted_at IS NULL;

CREATE TABLE IF NOT EXISTS stocks (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL ON CONFLICT REPLACE DEFAULT (unhex(printf('%012x', CAST(unixepoch('subsec') * 1000 AS INTEGER)) || '7' || substr(hex(randomblob(2)), 2, 3) || substr('89ab', 1 + abs(random()) % 4, 1) || substr(hex(randomblob(2)), 2, 3) || hex(randomblob(6)))),
    product_id BLOB NOT NULL REFERENCES products (id),
    on_hand TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '0',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, product_id)
);

-- Billing. A decimal is text.
CREATE TABLE IF NOT EXISTS plans (
    id BLOB PRIMARY KEY,
    sku TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    features TEXT,
    limits TEXT,
    metadata TEXT,
    active BOOLEAN DEFAULT TRUE,
    created_at TEXT,
    deleted_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_plans_sku ON plans (sku);

CREATE TABLE IF NOT EXISTS plan_prices (
    id BLOB PRIMARY KEY,
    plan_id BLOB NOT NULL REFERENCES plans (id),
    sku TEXT NOT NULL,
    "interval" TEXT NOT NULL,
    currency TEXT,
    base_price INTEGER NOT NULL,
    per_seat_price INTEGER DEFAULT 0,
    included_seats INTEGER DEFAULT 1,
    trial_duration INTEGER,
    metadata TEXT,
    active BOOLEAN DEFAULT TRUE,
    deleted_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_plan_prices_plan_id ON plan_prices (plan_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_plan_prices_sku ON plan_prices (sku);

CREATE TABLE IF NOT EXISTS add_ons (
    id BLOB PRIMARY KEY,
    sku TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    type TEXT NOT NULL,
    price INTEGER NOT NULL,
    currency TEXT,
    "interval" TEXT,
    unit TEXT DEFAULT 'unit',
    metadata TEXT,
    active BOOLEAN DEFAULT TRUE,
    deleted_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_add_ons_sku ON add_ons (sku);

CREATE TABLE IF NOT EXISTS plan_add_ons (
    plan_id BLOB NOT NULL REFERENCES plans (id),
    add_on_id BLOB NOT NULL,
    deleted_at TEXT,
    PRIMARY KEY (plan_id, add_on_id)
);

CREATE TABLE IF NOT EXISTS subscriptions (
    id BLOB PRIMARY KEY,
    tenant_id BLOB NOT NULL,
    plan_id BLOB NOT NULL,
    price_id BLOB NOT NULL,
    status TEXT NOT NULL,
    seats INTEGER DEFAULT 1,
    current_period_start TEXT,
    current_period_end TEXT,
    trial_ends_at TEXT,
    cancel_at_period_end BOOLEAN DEFAULT FALSE,
    external_id TEXT,
    metadata TEXT,
    created_at TEXT,
    updated_at TEXT,
    deleted_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_subscriptions_external_id ON subscriptions (external_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_subscriptions_tenant_id ON subscriptions (tenant_id);

CREATE TABLE IF NOT EXISTS subscription_items (
    id BLOB PRIMARY KEY,
    subscription_id BLOB NOT NULL REFERENCES subscriptions (id),
    add_on_id BLOB NOT NULL,
    quantity INTEGER DEFAULT 1,
    metadata TEXT,
    deleted_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_subscription_items_subscription_id ON subscription_items (subscription_id);

CREATE TABLE IF NOT EXISTS billing_taxes (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    rate TEXT NOT NULL CHECK (CAST(rate AS REAL) BETWEEN 0 AND 100),
    description TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    attributes TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '{}',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    PRIMARY KEY (tenant_id, id)
);

CREATE TABLE IF NOT EXISTS billing_trades (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    stage TEXT NOT NULL ON CONFLICT REPLACE DEFAULT 'invoice' CHECK (stage IN ('rfq', 'quote', 'order', 'invoice', 'receipt')),
    status TEXT NOT NULL CHECK (status IN ('draft', 'sent', 'declined', 'expired', 'void')),
    sent_by TEXT CHECK (sent_by IN ('buyer', 'seller')),
    buyer_id BLOB NOT NULL,
    buyer_kind TEXT NOT NULL CHECK (buyer_kind IN ('client', 'tenant')),
    seller_id BLOB NOT NULL,
    seller_kind TEXT NOT NULL CHECK (seller_kind IN ('client', 'tenant')),
    number TEXT,
    draft_number TEXT,
    date TEXT NOT NULL,
    due_date TEXT NOT NULL,
    currency TEXT NOT NULL CHECK (length(currency) = 3),
    bill_to TEXT,
    comments TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    sub_total INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 0,
    tax_total INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 0,
    total INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 0,
    amount_paid INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 0,
    balance_due INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 0,
    attributes TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '{}',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    reference TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '',
    delivery_date TEXT,
    deliver_to TEXT,
    PRIMARY KEY (tenant_id, id)
);
CREATE UNIQUE INDEX IF NOT EXISTS billing_trades_number ON billing_trades (tenant_id, number) WHERE number IS NOT NULL AND deleted_at IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS billing_trades_draft_number ON billing_trades (tenant_id, draft_number) WHERE draft_number IS NOT NULL AND deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS billing_trades_owed ON billing_trades (tenant_id, due_date) WHERE stage = 'invoice' AND status = 'sent' AND balance_due > 0 AND deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS billing_trades_buyer ON billing_trades (buyer_kind, buyer_id, due_date) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS billing_trades_seller ON billing_trades (seller_kind, seller_id, due_date) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS billing_trades_reference ON billing_trades (tenant_id, reference) WHERE reference <> '' AND deleted_at IS NULL;

CREATE TABLE IF NOT EXISTS billing_trade_lines (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    trade_id BLOB NOT NULL,
    position INTEGER NOT NULL,
    product_id BLOB,
    service_id BLOB,
    appointment_id BLOB,
    description TEXT NOT NULL,
    quantity TEXT NOT NULL CHECK (CAST(quantity AS REAL) >= 0),
    unit_price INTEGER,
    discount TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '0' CHECK (CAST(discount AS REAL) BETWEEN 0 AND 100),
    tax_ids TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '[]',
    sub_total INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 0,
    total INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 0,
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, trade_id) REFERENCES billing_trades (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, service_id) REFERENCES services (tenant_id, id),
    FOREIGN KEY (tenant_id, appointment_id) REFERENCES appointments (tenant_id, id),
    CHECK ((product_id IS NOT NULL) + (service_id IS NOT NULL) <= 1)
);
CREATE INDEX IF NOT EXISTS billing_trade_lines_trade ON billing_trade_lines (tenant_id, trade_id, position) WHERE deleted_at IS NULL;
-- The history of trades and their lines: every state each has been in, with the same columns and a history_id of its
-- own (a UUID v7, so in the order written). A ledger: rows are added by the changes themselves and never changed or
-- deleted, and nothing references the trade, so the history outlives it.
CREATE TABLE IF NOT EXISTS billing_trade_history (
    history_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    id BLOB NOT NULL,
    stage TEXT NOT NULL,
    status TEXT NOT NULL,
    sent_by TEXT,
    buyer_id BLOB NOT NULL,
    buyer_kind TEXT NOT NULL,
    seller_id BLOB NOT NULL,
    seller_kind TEXT NOT NULL,
    number TEXT,
    draft_number TEXT,
    date TEXT NOT NULL,
    due_date TEXT NOT NULL,
    currency TEXT NOT NULL,
    bill_to TEXT,
    comments TEXT NOT NULL,
    sub_total INTEGER NOT NULL,
    tax_total INTEGER NOT NULL,
    total INTEGER NOT NULL,
    amount_paid INTEGER NOT NULL,
    balance_due INTEGER NOT NULL,
    attributes TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    reference TEXT NOT NULL,
    delivery_date TEXT,
    deliver_to TEXT,
    PRIMARY KEY (tenant_id, history_id)
);
CREATE INDEX IF NOT EXISTS billing_trade_history_trade ON billing_trade_history (tenant_id, id, history_id);
CREATE TABLE IF NOT EXISTS billing_trade_line_history (
    history_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    id BLOB NOT NULL,
    trade_id BLOB NOT NULL,
    position INTEGER NOT NULL,
    product_id BLOB,
    service_id BLOB,
    appointment_id BLOB,
    description TEXT NOT NULL,
    quantity TEXT NOT NULL,
    unit_price INTEGER,
    discount TEXT NOT NULL,
    tax_ids TEXT NOT NULL,
    sub_total INTEGER NOT NULL,
    total INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    PRIMARY KEY (tenant_id, history_id)
);
CREATE INDEX IF NOT EXISTS billing_trade_line_history_trade ON billing_trade_line_history (tenant_id, trade_id, history_id);
CREATE TRIGGER IF NOT EXISTS billing_trade_history_unchanged BEFORE UPDATE ON billing_trade_history
    BEGIN SELECT RAISE(ABORT, 'the history of billing_trade_history is not changed'); END;
CREATE TRIGGER IF NOT EXISTS billing_trade_history_kept BEFORE DELETE ON billing_trade_history
    BEGIN SELECT RAISE(ABORT, 'the history of billing_trade_history is not changed'); END;
CREATE TRIGGER IF NOT EXISTS billing_trade_line_history_unchanged BEFORE UPDATE ON billing_trade_line_history
    BEGIN SELECT RAISE(ABORT, 'the history of billing_trade_line_history is not changed'); END;
CREATE TRIGGER IF NOT EXISTS billing_trade_line_history_kept BEFORE DELETE ON billing_trade_line_history
    BEGIN SELECT RAISE(ABORT, 'the history of billing_trade_line_history is not changed'); END;

CREATE TABLE IF NOT EXISTS billing_payments (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    trade_id BLOB NOT NULL,
    number TEXT,
    date TEXT NOT NULL,
    amount INTEGER NOT NULL CHECK (amount > 0),
    method TEXT NOT NULL CHECK (method IN ('cash', 'cheque', 'card', 'bank_transfer', 'other')),
    status TEXT NOT NULL CHECK (status IN ('processing', 'succeeded', 'failed', 'void')),
    refunded INTEGER NOT NULL ON CONFLICT REPLACE DEFAULT 0,
    attributes TEXT NOT NULL ON CONFLICT REPLACE DEFAULT '{}',
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, trade_id) REFERENCES billing_trades (tenant_id, id) ON DELETE CASCADE,
    CHECK (refunded >= 0 AND refunded <= amount)
);
CREATE UNIQUE INDEX IF NOT EXISTS billing_payments_number ON billing_payments (tenant_id, number) WHERE number IS NOT NULL AND deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS billing_payments_trade ON billing_payments (tenant_id, trade_id) WHERE deleted_at IS NULL;

CREATE TABLE IF NOT EXISTS billing_counters (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    document TEXT NOT NULL CHECK (document IN ('trade', 'payment', 'draft')),
    scope TEXT NOT NULL,
    next INTEGER NOT NULL CHECK (next >= 2),
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    updated_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    deleted_at TEXT,
    PRIMARY KEY (tenant_id, document, scope)
);

-- Messaging.
CREATE TABLE IF NOT EXISTS messages (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    client_id BLOB NOT NULL,
    member_id BLOB NOT NULL,
    sender TEXT NOT NULL CHECK (sender IN ('client', 'member')),
    body TEXT NOT NULL,
    read_at TEXT,
    reactions TEXT NOT NULL DEFAULT '[]',
    reply_to BLOB,
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    avatar TEXT,
    time TEXT,
    mark TEXT,
    mark_read TEXT,
    metadata TEXT NOT NULL DEFAULT '{}',
    PRIMARY KEY (tenant_id, id)
);
CREATE INDEX IF NOT EXISTS messages_pair ON messages (tenant_id, client_id, member_id, id);
CREATE INDEX IF NOT EXISTS messages_member ON messages (tenant_id, member_id, id);

-- Attachments.
CREATE TABLE IF NOT EXISTS attachments (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    client_id BLOB NOT NULL,
    member_id BLOB NOT NULL,
    name TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    bytes BLOB NOT NULL,
    created_at TEXT NOT NULL ON CONFLICT REPLACE DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00')),
    PRIMARY KEY (tenant_id, id)
);
