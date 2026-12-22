ALTER TABLE requests ADD COLUMN is_favorite INTEGER NOT NULL DEFAULT 0;
ALTER TABLE requests ADD COLUMN is_pinned INTEGER NOT NULL DEFAULT 0;

CREATE INDEX IF NOT EXISTS idx_requests_favorite ON requests(is_favorite) WHERE is_favorite = 1;
CREATE INDEX IF NOT EXISTS idx_requests_pinned ON requests(is_pinned) WHERE is_pinned = 1;
