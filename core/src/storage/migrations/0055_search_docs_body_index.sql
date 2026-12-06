CREATE INDEX search_docs_with_body ON search_docs (email_id) WHERE has_body = 1;
