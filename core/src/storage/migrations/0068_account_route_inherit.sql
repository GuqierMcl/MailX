-- Upgrade pre-network default `'direct'` routes to `'inherit'` so existing mail
-- accounts and Cloud Sync vaults follow the application default network route,
-- matching the pre-network `settings.json` upgrade for translation and AI.
-- Accounts or sync backends with an explicit custom proxy (`'custom'` / `'proxy'`)
-- are untouched, and any `'direct'` choice saved after this one-time migration
-- stays `'direct'`.
UPDATE network_routes
SET kind = 'inherit'
WHERE kind = 'direct';

UPDATE e2ee_sync_state
SET config_json = json_set(config_json, '$.route.kind', 'inherit')
WHERE json_valid(config_json) = 1
  AND json_type(config_json, '$.route') = 'object'
  AND json_extract(config_json, '$.route.kind') = 'direct';
