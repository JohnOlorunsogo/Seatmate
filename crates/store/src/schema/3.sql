-- Deleted words leave the search index at once, instead of being marked as deleted.
INSERT INTO utterance_search (utterance_search, rank) VALUES ('secure-delete', 1);
