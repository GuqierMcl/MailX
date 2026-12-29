-- Positive IDs belong to audit events, negative IDs to failure aggregates.
WITH logins AS (
    SELECT id,created_at,action,detail_json AS data,
           CASE WHEN action='oidc_login' THEN 'oidc' ELSE 'local' END AS method
    FROM web_successful_logins WHERE created_at>=?1
), events(at,id,kind,reason,method,browser,os,ip,label,first_at,attempts) AS (
    SELECT created_at,id,'success',action,method,data->>'browser',data->>'os',data->>'loginIp',NULL,created_at,1 FROM logins
    UNION ALL
    SELECT created_at,id,'ended',detail_json->>'reason',detail_json->>'loginMethod',detail_json->>'browser',
           detail_json->>'os',detail_json->>'loginIp',detail_json->>'label',created_at,1
    FROM audit_log WHERE action='web_session_ended' AND created_at>=?1
    UNION ALL
    SELECT last_at,-id,CASE WHEN reason='limited' THEN 'limited' ELSE 'failure' END,reason,method,browser,os,ip,NULL,first_at,attempts
    FROM web_login_failure_buckets WHERE last_at>=?1
)
SELECT * FROM events WHERE at BETWEEN ?1 AND ?2 AND (?3='all' OR kind=?3) AND (?4='all' OR method=?4)
    AND (at,id)<(?5,?6) ORDER BY at DESC,id DESC LIMIT 31
