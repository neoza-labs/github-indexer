-- Create indexed_items table for tracking indexed documents
CREATE TABLE IF NOT EXISTS indexed_items (
    id UUID PRIMARY KEY,
    item_type VARCHAR(50) NOT NULL,
    source_id VARCHAR(255) NOT NULL,
    repository VARCHAR(255) NOT NULL,
    path VARCHAR(500),
    content_hash VARCHAR(64) NOT NULL,
    last_indexed_at TIMESTAMPTZ NOT NULL,
    metadata JSONB,
    UNIQUE(item_type, source_id)
);

-- Create indexes for efficient queries
CREATE INDEX IF NOT EXISTS idx_indexed_items_repository ON indexed_items(repository);
CREATE INDEX IF NOT EXISTS idx_indexed_items_last_indexed ON indexed_items(last_indexed_at);
CREATE INDEX IF NOT EXISTS idx_indexed_items_item_type ON indexed_items(item_type);
CREATE INDEX IF NOT EXISTS idx_indexed_items_content_hash ON indexed_items(content_hash);

-- Create a GIN index on metadata JSONB column for efficient JSON queries
CREATE INDEX IF NOT EXISTS idx_indexed_items_metadata ON indexed_items USING GIN (metadata);
