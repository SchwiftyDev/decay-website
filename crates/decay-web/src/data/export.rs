//! Account-owned data export (F-23).
//!
//! One read of the rows an account owns, serialized as one JSON object. The
//! export deliberately excludes credentials, recovery-code hashes, session
//! hashes, device request codes, audit rows and budget/idempotency machinery:
//! those are security or operational records, not the person's data.
//!
//! The query is parameterized and reads one snapshot. Asset bytes are not
//! copied into the export; a version carries its content hash, size and the
//! authored manifest, while the bytes stay in the content store.
//!
//! @requirements F-23

use sqlx::PgPool;
use uuid::Uuid;

use crate::error::{Error, Result};

/// Version of the export envelope. A reader refuses a version it does not know.
pub const EXPORT_VERSION: u32 = 1;

const EXPORT_SQL: &str = r"
SELECT jsonb_build_object(
  'version', $2::int,
  'exported_at', $3::bigint,
  'account', (
    SELECT to_jsonb(a)
      FROM (
        SELECT id, user_number, handle, display_name, date_of_birth, role, state,
               created_at, deleted_at
          FROM account
         WHERE id = $1
      ) a
  ),
  'identities', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'provider', provider,
      'subject', subject,
      'created_at', created_at
    ) ORDER BY provider, subject)
      FROM account_identity
     WHERE account_id = $1
  ), '[]'::jsonb),
  'avatar', (
    SELECT jsonb_build_object(
      'revision', a.revision,
      'hash', a.look_hash,
      'look', l.bytes,
      'updated_at', a.updated_at
    )
      FROM avatar a
      JOIN avatar_look l ON l.hash = a.look_hash
     WHERE a.account_id = $1
  ),
  'avatar_revisions', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'revision', r.revision,
      'hash', r.look_hash,
      'look', l.bytes,
      'created_at', r.created_at
    ) ORDER BY r.revision)
      FROM avatar_revision r
      JOIN avatar_look l ON l.hash = r.look_hash
     WHERE r.account_id = $1
  ), '[]'::jsonb),
  'avatar_presets', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'id', p.id,
      'name', p.name,
      'hash', p.look_hash,
      'look', l.bytes,
      'visibility', p.visibility,
      'created_at', p.created_at
    ) ORDER BY p.created_at, p.id)
      FROM avatar_preset p
      JOIN avatar_look l ON l.hash = p.look_hash
     WHERE p.account_id = $1
  ), '[]'::jsonb),
  'assets', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'id', a.id,
      'slug', a.slug,
      'title', a.title,
      'kind', a.kind,
      'moderation', a.moderation,
      'custody', a.custody,
      'price_debucks', a.price_debucks,
      'license', a.license,
      'current_version', a.current_version,
      'created_at', a.created_at,
      'updated_at', a.updated_at,
      'versions', COALESCE((
        SELECT jsonb_agg(jsonb_build_object(
          'version', v.version,
          'content_hash', v.content_hash,
          'bytes', v.bytes,
          'manifest', v.manifest,
          'created_at', v.created_at
        ) ORDER BY v.version)
          FROM asset_version v
         WHERE v.asset_id = a.id
      ), '[]'::jsonb),
      'dependencies', COALESCE((
        SELECT jsonb_agg(jsonb_build_object(
          'asset_id', d.depends_on,
          'mode', d.mode,
          'version_range', d.version_range,
          'created_at', d.created_at
        ) ORDER BY d.depends_on)
          FROM asset_dependency d
         WHERE d.asset_id = a.id
      ), '[]'::jsonb)
    ) ORDER BY a.created_at, a.id)
      FROM asset a
     WHERE a.account_id = $1
  ), '[]'::jsonb),
  'favourites', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'asset_id', f.asset,
      'slug', a.slug,
      'title', a.title,
      'kind', a.kind,
      'created_at', f.created_at
    ) ORDER BY f.created_at DESC, f.asset)
      FROM favourite f
      JOIN asset a ON a.id = f.asset
     WHERE f.account = $1
  ), '[]'::jsonb),
  'friendships', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'direction', CASE WHEN f.requester = $1 THEN 'outgoing' ELSE 'incoming' END,
      'state', f.state,
      'other_handle', o.handle,
      'other_number', o.user_number,
      'created_at', f.created_at,
      'updated_at', f.updated_at
    ) ORDER BY f.created_at, f.requester, f.addressee)
      FROM friendship f
      LEFT JOIN account o
        ON o.id = CASE WHEN f.requester = $1 THEN f.addressee ELSE f.requester END
     WHERE f.requester = $1 OR f.addressee = $1
  ), '[]'::jsonb),
  'follows', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'direction', CASE WHEN f.follower = $1 THEN 'outgoing' ELSE 'incoming' END,
      'other_handle', o.handle,
      'other_number', o.user_number,
      'created_at', f.created_at
    ) ORDER BY f.created_at, f.follower, f.followed)
      FROM follow f
      LEFT JOIN account o
        ON o.id = CASE WHEN f.follower = $1 THEN f.followed ELSE f.follower END
     WHERE f.follower = $1 OR f.followed = $1
  ), '[]'::jsonb),
  'experiences', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'id', e.id,
      'handle', e.handle,
      'moderation', e.moderation,
      'created_at', e.created_at,
      'published_at', e.published_at,
      'asset_id', e.asset_id,
      'look_hash', e.look_hash
    ) ORDER BY e.created_at, e.id)
      FROM experience e
     WHERE e.account_id = $1
  ), '[]'::jsonb),
  'storage_objects', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'experience_id', o.experience_id,
      'hash', o.hash,
      'bytes', o.bytes,
      'refcount', o.refcount,
      'committed_at', o.committed_at,
      'reclaim_after', o.reclaim_after
    ) ORDER BY o.committed_at, o.experience_id, o.hash)
      FROM storage_object o
      JOIN experience e ON e.id = o.experience_id
     WHERE e.account_id = $1
  ), '[]'::jsonb),
  'storage_reservations', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'id', r.id,
      'experience_id', r.experience_id,
      'hash', r.hash,
      'bytes', r.bytes,
      'window_start', r.window_start,
      'created_at', r.created_at,
      'committed_at', r.committed_at,
      'released_at', r.released_at
    ) ORDER BY r.created_at, r.id)
      FROM storage_reservation r
     WHERE r.account_id = $1
  ), '[]'::jsonb),
  'sessions', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'auth_level', s.auth_level,
      'amr', s.amr,
      'issued_at', s.issued_at,
      'expires_at', s.expires_at,
      'revoked_at', s.revoked_at
    ) ORDER BY s.issued_at, s.expires_at)
      FROM web_session s
     WHERE s.subject_pseudonym = (SELECT pseudonym FROM account WHERE id = $1)
  ), '[]'::jsonb),
  'device_chains', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'id', d.id,
      'counter', d.counter,
      'created_at', d.created_at,
      'last_rotation', d.last_rotation,
      'revoked_at', d.revoked_at
    ) ORDER BY d.created_at, d.id)
      FROM device_chain d
     WHERE d.account_pseudonym = (SELECT pseudonym FROM account WHERE id = $1)
  ), '[]'::jsonb)
)::text  ";

/// Export one account's owned rows. The caller supplies the snapshot time so
/// the envelope is reproducible in tests.
pub async fn export_account(pool: &PgPool, account: Uuid, now: i64) -> Result<serde_json::Value> {
    let version = i32::try_from(EXPORT_VERSION).unwrap_or(i32::MAX);
    let text: String = sqlx::query_scalar(EXPORT_SQL)
        .bind(account)
        .bind(version)
        .bind(now)
        .fetch_one(pool)
        .await?;
    serde_json::from_str(&text)
        .map_err(|error| Error::Parse(format!("account export was not valid JSON: {error}")))
}
