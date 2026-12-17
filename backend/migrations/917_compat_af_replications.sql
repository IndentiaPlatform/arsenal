-- Rename this wave's replication table out of the way of wave-tools
-- (review C4).
--
-- Migration 901 created `compat_replications`. wave-tools' migration 1101
-- creates a table with the same name and a different schema, with
-- `IF NOT EXISTS`. Once the branches merge, 901 would run first and 1101
-- would silently keep the wrong table. Renaming it here, between the two,
-- lets each wave keep its own table until the merge picks one owner.
--
-- The rename is guarded: it touches only a `compat_replications` that has
-- 901's `replication_key` column, and only if `compat_af_replications`
-- doesn't exist yet. The primary-key index and the unique indexes are
-- renamed with the table. Otherwise 1101's primary key would collide with
-- `compat_replications_pkey`, and its `CREATE INDEX IF NOT EXISTS` of the
-- same names would be skipped.
DO $$
BEGIN
    IF to_regclass('compat_af_replications') IS NULL
       AND EXISTS (
           SELECT 1 FROM information_schema.columns
            WHERE table_schema = current_schema()
              AND table_name = 'compat_replications'
              AND column_name = 'replication_key')
    THEN
        ALTER TABLE compat_replications RENAME TO compat_af_replications;
        ALTER INDEX IF EXISTS compat_replications_pkey
            RENAME TO compat_af_replications_pkey;
        ALTER INDEX IF EXISTS uq_compat_replications_target
            RENAME TO uq_compat_af_replications_target;
        ALTER INDEX IF EXISTS uq_compat_replications_pull
            RENAME TO uq_compat_af_replications_pull;
        ALTER INDEX IF EXISTS uq_compat_replications_key
            RENAME TO uq_compat_af_replications_key;
    END IF;
END
$$;
