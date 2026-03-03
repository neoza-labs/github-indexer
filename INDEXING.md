# Indexing Documentation

This document explains in detail what content is indexed from GitHub and how it's structured for the RAG system.

## Content Sources

### 1. Repository Files

**What Gets Indexed:**
- `README.md` (all variants)
- `CONTRIBUTING.md`
- `CHANGELOG.md`
- Documentation directories (`docs/`, `documentation/`)
- Source code files matching configured patterns
- Configuration files (YAML, TOML, Dockerfiles)

**Excluded:**
- Binary files (images, PDFs, compiled binaries)
- Lock files (`Cargo.lock`, `package-lock.json`, etc.)
- Generated code directories (`target/`, `node_modules/`, `dist/`, `build/`)
- Files larger than configured size limit (default: 500KB)

**Processing:**
- Large files are chunked (max ~1000 tokens per chunk)
- Code comments and docstrings are preserved
- File metadata includes path, last modified date, repository

**Example Indexed Content:**
```json
{
  "text": "# ApexOps Gateway\n\nThe gateway service provides...",
  "metadata": {
    "source_type": "file",
    "source_id": "neoza-labs/apexops-gateway/README.md",
    "repository": "neoza-labs/apexops-gateway",
    "title": "neoza-labs/apexops-gateway - README.md",
    "url": "https://github.com/neoza-labs/apexops-gateway/blob/main/README.md",
    "path": "README.md",
    "created_at": "2024-01-15T10:30:00Z",
    "updated_at": "2024-02-20T14:22:00Z"
  }
}
```

### 2. Issues

**What Gets Indexed:**
- Issue title and body
- Top-level comments (future enhancement)
- Labels and assignees as metadata
- Open issues
- Closed issues from last N days (configurable, default: 90 days)

**Excluded:**
- Very old closed issues
- Issues with specific labels (configurable)

**Format:**
```markdown
# Issue #123: Unable to authenticate with service

Description of the issue...

Labels: bug, authentication, high-priority
Assignees: alice, bob
```

**Example Document:**
```json
{
  "text": "# Issue #42: Memory leak in webhook handler\n\nWe've observed...",
  "metadata": {
    "source_type": "issue",
    "source_id": "123456789",
    "repository": "neoza-labs/github-indexer",
    "title": "Issue #42: Memory leak in webhook handler",
    "url": "https://github.com/neoza-labs/github-indexer/issues/42",
    "labels": ["bug", "memory-leak", "priority-high"],
    "created_at": "2024-02-15T09:00:00Z",
    "updated_at": "2024-02-20T16:30:00Z"
  }
}
```

### 3. Pull Requests

**What Gets Indexed:**
- PR title and description
- State (open, merged, closed)
- Review comments (future enhancement)
- Diff summary (not full diff)
- Links to related issues

**Filtering:**
- Open PRs
- Merged PRs from last N days (configurable, default: 180 days)
- Closed but not merged PRs (optional)

**Format:**
```markdown
# Pull Request #456: Add rate limiting to API

Description of changes...

State: merged
Merged at: 2024-02-15T14:30:00Z
```

**Example Document:**
```json
{
  "text": "# PR #78: Implement incremental sync\n\nThis PR adds support for...",
  "metadata": {
    "source_type": "pull_request",
    "source_id": "987654321",
    "repository": "neoza-labs/github-indexer",
    "title": "PR #78: Implement incremental sync",
    "url": "https://github.com/neoza-labs/github-indexer/pull/78",
    "created_at": "2024-02-10T11:00:00Z",
    "updated_at": "2024-02-15T14:30:00Z"
  }
}
```

### 4. Discussions (Future)

**What Will Be Indexed:**
- Discussion title and body
- Category
- Top answers
- Upvote counts

**Note:** Requires GraphQL API implementation (not yet available).

### 5. Wiki Pages (Future)

**What Will Be Indexed:**
- All wiki pages
- Full markdown content
- Headings as metadata
- Page hierarchy

**Note:** Requires git clone of wiki repository (not yet implemented).

## Document Structure

All indexed documents follow this structure:

```rust
pub struct Document {
    pub text: String,        // The actual content to embed
    pub metadata: DocumentMetadata,
}

pub struct DocumentMetadata {
    pub source_type: String,      // "file", "issue", "pull_request", etc.
    pub source_id: String,         // Unique ID from GitHub
    pub repository: String,        // "owner/repo"
    pub title: String,             // Human-readable title
    pub url: String,               // Direct link to content
    pub path: Option<String>,      // File path (if applicable)
    pub labels: Option<Vec<String>>, // Labels/tags
    pub created_at: DateTime<Utc>, // Creation timestamp
    pub updated_at: DateTime<Utc>, // Last update timestamp
}
```

## Chunking Strategy

Large documents are split into chunks to fit embedding model limits:

- **Max chunk size**: ~1000 tokens (~4000 characters)
- **Splitting**: By lines, preserving context
- **Overlap**: None (future: add overlapping chunks)
- **Metadata**: Each chunk gets `(chunk N)` suffix in title

Example:
```
README.md (5000 chars) →
  - README.md (chunk 1)
  - README.md (chunk 2)
```

## Pattern Matching

Repository pattern matching supports wildcards:

| Pattern | Matches |
|---------|---------|
| `apexops-*` | `apexops-gateway`, `apexops-infra` |
| `*-service` | `embedding-service`, `llm-service` |
| `twin-*` | `twin-runtime`, `twin-api` |
| `*test*` | `test-repo`, `integration-tests` |

File patterns use glob syntax:
- `**/*.md` - All markdown files
- `**/*.rs` - All Rust files
- `**/Dockerfile` - All Dockerfiles

## Change Detection

Content changes are detected using SHA-256 hashing:

1. Calculate hash of current content
2. Compare with stored hash in PostgreSQL
3. If different or new, re-index
4. Update stored hash

This enables efficient incremental syncing without re-embedding unchanged content.

## Metadata Storage

Indexed items are tracked in PostgreSQL:

```sql
CREATE TABLE indexed_items (
    id UUID PRIMARY KEY,
    item_type VARCHAR(50),           -- file, issue, pr, etc.
    source_id VARCHAR(255),           -- GitHub ID
    repository VARCHAR(255),          -- owner/repo
    path VARCHAR(500),                -- File path (if applicable)
    content_hash VARCHAR(64),         -- SHA-256 of content
    last_indexed_at TIMESTAMPTZ,      -- When last indexed
    metadata JSONB                    -- Full metadata
);
```

## Embedding Collection

All documents are stored in the embedding service under the `github` collection with metadata:

```json
{
  "collection": "github",
  "embedding": [0.123, -0.456, ...],
  "metadata": {
    "source_type": "file",
    "repository": "neoza-labs/apexops-gateway",
    "title": "README.md",
    "url": "https://github.com/...",
    "labels": ["documentation"],
    "indexed_at": "2024-02-27T10:00:00Z"
  }
}
```

## Query Examples

When the RAG system receives queries, it searches across all indexed content:

**Query:** "How do I deploy the gateway?"

**Retrieved Documents:**
1. `apexops-gateway/README.md` - Deployment section
2. `apexops-infra/docs/deployment.md` - Infrastructure guide
3. `Issue #123: Deployment fails on staging` - Troubleshooting

**Query:** "What authentication methods are supported?"

**Retrieved Documents:**
1. `apexops-gateway/docs/authentication.md`
2. `PR #456: Add OAuth support` - Description
3. `Issue #789: JWT token expiration` - Discussion

## Best Practices

### For Repository Owners

1. **Write comprehensive READMEs**: They're prioritized in indexing
2. **Use clear issue titles**: Helps with semantic search
3. **Label issues properly**: Labels become searchable metadata
4. **Keep docs up to date**: Old docs reduce retrieval quality
5. **Use discussions**: For Q&A that should be searchable

### For System Operators

1. **Review patterns regularly**: Ensure relevant repos are included
2. **Monitor rate limits**: Adjust sync frequency if hitting limits
3. **Clean stale data**: Remove old closed issues/PRs
4. **Tune chunking**: Adjust chunk size based on embedding model
5. **Test queries**: Validate retrieval quality with real questions

## Performance Characteristics

| Operation | Typical Time | Notes |
|-----------|--------------|-------|
| Index single file | 1-2 seconds | Including embedding |
| Index repository | 2-5 minutes | Depends on file count |
| Index organization | 30-120 minutes | Depends on repo count |
| Incremental sync | 5-10 minutes | Only changed items |
| Webhook trigger | < 1 minute | Single item re-index |

## Limitations

1. **No comment threads**: Issue/PR comments not yet indexed
2. **No code execution**: Source code is indexed as text only
3. **No image OCR**: Images in docs are not processed
4. **No video content**: Video descriptions not extracted
5. **No external links**: Links to external docs not followed

## Future Enhancements

- [ ] Index issue/PR comment threads
- [ ] Support GitHub Discussions via GraphQL
- [ ] Clone and index wiki repositories
- [ ] Extract metadata from code (function signatures, etc.)
- [ ] Support GitHub Gists
- [ ] Index GitHub Actions workflow files
- [ ] Support organization-level search
- [ ] Semantic deduplication of similar content
