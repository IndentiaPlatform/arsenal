-- Stages may also have the `none` category (REQ-LIFECYCLE-025: PATCH changes
-- a project stage's category, e.g. to `none`). Migration 800 allowed only
-- `promote` and `release`.
ALTER TABLE compat_lc_stages DROP CONSTRAINT IF EXISTS compat_lc_stages_category_check;
ALTER TABLE compat_lc_stages
    ADD CONSTRAINT compat_lc_stages_category_check
    CHECK (category IN ('promote', 'release', 'none'));
