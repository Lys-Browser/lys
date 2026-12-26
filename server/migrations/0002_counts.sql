-- The computers that agreed to be counted. Only totals by day: nothing here tells one computer from another, or
-- that two values come from the same one.
CREATE TABLE counts (
    day   date   NOT NULL,
    -- `day`, `week`, `month` and `new` count computers, `version`, `windows` and `language` say what they use.
    kind  text   NOT NULL,
    value text   NOT NULL,
    total bigint NOT NULL,
    PRIMARY KEY (day, kind, value)
);

-- Who can open the panel. It is only given by hand, in the database.
ALTER TABLE accounts ADD COLUMN admin boolean NOT NULL DEFAULT false;
