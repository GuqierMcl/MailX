ALTER TABLE sender_rules
    ADD COLUMN category_override TEXT
    CHECK (category_override IS NULL OR category_override IN ('personal', 'notifications', 'newsletters'));

ALTER TABLE sender_rules
    ADD COLUMN show_in_main_list INTEGER NOT NULL DEFAULT 0
    CHECK (show_in_main_list IN (0, 1));

CREATE INDEX sender_rules_categories
    ON sender_rules (address)
    WHERE category_override IS NOT NULL OR show_in_main_list = 1;

ALTER TABLE messages
    ADD COLUMN detected_category TEXT NOT NULL DEFAULT 'personal'
    CHECK (detected_category IN ('personal', 'notifications', 'newsletters'));

ALTER TABLE messages
    ADD COLUMN is_code_candidate INTEGER NOT NULL DEFAULT 0
    CHECK (is_code_candidate IN (0, 1));

CREATE INDEX messages_detected_category
    ON messages (account_id, folder_id, detected_category, received_at DESC, id DESC);

-- Backfill verification-code candidates on already-cached headers.
UPDATE messages
SET is_code_candidate = 1
WHERE length(subject) <= 512
  AND lower(ltrim(subject)) NOT LIKE 're:%'
  AND lower(ltrim(subject)) NOT LIKE 'fwd:%'
  AND lower(ltrim(subject)) NOT LIKE 'fw:%'
  AND ltrim(subject) NOT LIKE '回复:%'
  AND ltrim(subject) NOT LIKE '回复：%'
  AND ltrim(subject) NOT LIKE '转发:%'
  AND ltrim(subject) NOT LIKE '转发：%'
  AND lower(subject) NOT LIKE '%newsletter%'
  AND lower(subject) NOT LIKE '%weekly digest%'
  AND subject NOT LIKE '%周刊%'
  AND subject NOT LIKE '%月刊%'
  AND (
      lower(subject) LIKE '%verification code%'
      OR lower(subject) LIKE '%security code%'
      OR lower(subject) LIKE '%authentication code%'
      OR lower(subject) LIKE '%confirmation code%'
      OR lower(subject) LIKE '%login code%'
      OR lower(subject) LIKE '%sign-in code%'
      OR lower(subject) LIKE '%sign in code%'
      OR lower(subject) LIKE '%one-time password%'
      OR lower(subject) LIKE '%one time password%'
      OR lower(subject) LIKE '%one-time code%'
      OR lower(subject) LIKE '%one time code%'
      OR subject LIKE '%验证码%'
      OR subject LIKE '%驗證碼%'
      OR subject LIKE '%校验码%'
      OR subject LIKE '%校驗碼%'
      OR subject LIKE '%动态密码%'
      OR subject LIKE '%動態密碼%'
      OR subject LIKE '%动态码%'
      OR subject LIKE '%動態碼%'
  );

-- Backfill newsletters before automated notifications when explicit newsletter signals match,
-- while never demoting a verification-code candidate.
UPDATE messages
SET detected_category = 'newsletters'
WHERE is_code_candidate = 0
  AND (
      lower(from_address) LIKE 'newsletter@%'
      OR lower(from_address) LIKE 'newsletters@%'
      OR lower(from_address) LIKE 'digest@%'
      OR lower(from_address) LIKE 'weekly@%'
      OR lower(from_address) LIKE 'monthly@%'
      OR lower(from_address) LIKE 'marketing@%'
      OR lower(from_address) LIKE 'promo@%'
      OR lower(from_address) LIKE 'promotions@%'
      OR lower(from_address) LIKE 'editorial@%'
      OR lower(from_address) LIKE '%-newsletter@%'
      OR lower(from_address) LIKE '%.newsletter@%'
      OR lower(from_address) LIKE '%@substack.com'
      OR lower(from_address) LIKE '%@%.substack.com'
      OR lower(from_address) LIKE '%@beehiiv.com'
      OR lower(from_address) LIKE '%@mail.beehiiv.com'
      OR lower(from_address) LIKE '%@buttondown.email'
      OR lower(from_address) LIKE '%@convertkit.com'
      OR lower(from_address) LIKE '%@ck.page'
      OR lower(from_address) LIKE '%@ghost.io'
      OR lower(subject) LIKE '%newsletter%'
      OR lower(subject) LIKE '%weekly digest%'
      OR lower(subject) LIKE '%daily digest%'
      OR subject LIKE '%周刊%'
      OR subject LIKE '%月刊%'
      OR subject LIKE '%新闻通讯%'
  );

-- Backfill transactional and automated notifications.
UPDATE messages
SET detected_category = 'notifications'
WHERE is_code_candidate = 1
   OR (
       detected_category = 'personal'
       AND (
           lower(from_address) LIKE 'noreply@%'
           OR lower(from_address) LIKE 'no-reply@%'
           OR lower(from_address) LIKE 'donotreply@%'
           OR lower(from_address) LIKE 'do-not-reply@%'
           OR lower(from_address) LIKE '%-noreply@%'
           OR lower(from_address) LIKE '%_noreply@%'
           OR lower(from_address) LIKE '%.noreply@%'
           OR lower(from_address) LIKE '%+noreply@%'
           OR lower(from_address) LIKE '%-no-reply@%'
           OR lower(from_address) LIKE 'mailer-daemon@%'
           OR lower(from_address) LIKE 'postmaster@%'
           OR lower(from_address) LIKE 'notification@%'
           OR lower(from_address) LIKE 'notifications@%'
           OR lower(from_address) LIKE 'notify@%'
           OR lower(from_address) LIKE 'alert@%'
           OR lower(from_address) LIKE 'alerts@%'
           OR lower(from_address) LIKE 'security@%'
           OR lower(from_address) LIKE 'billing@%'
           OR lower(from_address) LIKE 'receipt@%'
           OR lower(from_address) LIKE 'receipts@%'
           OR lower(from_address) LIKE 'invoice@%'
           OR lower(from_address) LIKE 'invoices@%'
           OR lower(from_address) LIKE 'verify@%'
           OR lower(from_address) LIKE 'verification@%'
           OR lower(from_address) LIKE 'auth@%'
           OR lower(from_address) LIKE 'builds@%'
           OR lower(from_address) LIKE 'ci@%'
           OR lower(from_address) LIKE 'bot@%'
           OR lower(from_address) LIKE 'dependabot@%'
           OR lower(from_address) LIKE 'status@%'
           OR lower(from_address) LIKE 'daemon@%'
           OR lower(from_address) LIKE 'automated@%'
           OR lower(from_address) LIKE 'system@%'
           OR lower(from_address) LIKE 'bounce@%'
           OR lower(from_address) LIKE 'bounces@%'
       )
   );
