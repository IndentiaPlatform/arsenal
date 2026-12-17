-- AWS IAM role mapping of the Access layer (compat/PLAN-access.md task 7.4,
-- REQ-ACCESS-055): at most one IAM role ARN per native user. The row goes
-- with the user.
CREATE TABLE IF NOT EXISTS compat_ax_iam_roles (
    user_id    UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    iam_role   TEXT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
