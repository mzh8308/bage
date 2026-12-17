CREATE TABLE cloud_history_state(partition_key TEXT PRIMARY KEY, schema_version INTEGER NOT NULL, payload TEXT NOT NULL) WITHOUT ROWID
CREATE TABLE history (
        account TEXT NOT NULL,
        id TEXT NOT NULL,
        sort_time INTEGER NOT NULL,
        mode TEXT NOT NULL,
        characters INTEGER NOT NULL,
        duration_ms INTEGER,
        utterance_id TEXT,
        audio_file TEXT,
        item TEXT NOT NULL,
        PRIMARY KEY (account, id)
    ) WITHOUT ROWID
CREATE INDEX history_audio ON history (audio_file) WHERE audio_file IS NOT NULL
CREATE INDEX history_cloud_candidate_order ON history(account,json_extract(item,'$.cloudOrigin.environment'),json_extract(item,'$.cloudOrigin.baseUrl'),sort_time DESC,id DESC)
CREATE INDEX history_cloud_request ON history(account,json_extract(item,'$.cloudOrigin.environment'),json_extract(item,'$.cloudOrigin.baseUrl'),utterance_id)
CREATE INDEX history_cloud_session ON history(account,json_extract(item,'$.cloudOrigin.environment'),json_extract(item,'$.cloudOrigin.baseUrl'),json_extract(item,'$.sessionId'))
CREATE INDEX history_order ON history (account, sort_time DESC, id DESC, characters)
