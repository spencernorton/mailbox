# Search

What the search field does with free text: words with no operators,
quotes or brackets. A search with operators (`from:`, `subject:`, a quoted
phrase) keeps its exact meaning and is not ranked; this page is about the
rest.

## The index

`mailrs_store::search` keeps one document per message the store has held:

- `search_docs`: the document, its message, thread and date, and whether
  it is `kept`.
- `search_text`: FTS5 over the subject, the people (names and addresses,
  which the tokenizer splits at `@` and `.`, so a company finds mail from
  its domain) and the words (the body's text, or the words of its HTML,
  or the preview until a body arrives), with diacritics folded.
- `search_vectors`: the BGE Small passage vectors for search by meaning.

Triggers on `messages` and `bodies` keep it in step (schema version 72).
`search_words` (schema version 73) is an `fts5vocab` view of the words
`search_text` holds, with how many documents hold each; it stores nothing
of its own.

A message's body comes when it is opened, so mail in the sync window is
indexed by its preview until then: on 14 December 2026, 751 of the 1,085
messages in a test mailbox's store were, and a word past a message's first lines
found nothing. `AccountSync::recent_words_step` reads their text: after
the window is whole and before the older mail, it takes the newest fifty
stored messages whose words are still their preview (`search::wordless`),
asks the server for their plain text (`MailBackend::texts_of`; Microsoft
365 answers with a `$batch` of `me/messages/{id}?$select=body`, twenty to
a request, as plain text) and puts it in place of the preview
(`search::set_words`), letting the message's vectors go so it is embedded
again with its words. A body that came meanwhile keeps its own words. Each
message is asked for once a run. Servers that cannot answer `Unsupported`.
Mail older than the sync window that the store never held is read in too:
once the window is whole, `AccountSync::older_mail_step` pages through the
account's older mail, newest first, outside the Trash, the Junk and the
Drafts, and adds each message as a kept document with its words
(`search::add_kept`), keeping its place in `search_history`. Microsoft 365
pages its mail with plain-text bodies, 50 a request; servers that cannot
answer `Unsupported` and leave old mail to their own search. The embedding
step then embeds those documents like the rest.
A body's words stay after the body cache lets the body go. A thread the
sync window lets go is marked kept first (`window::prune_window`), so its
documents stay: a search goes on finding old mail, and the listing fetches
a hit on it from the server. Mail a server no longer holds, mail a person
erased, and a kept document the server no longer returns leave the index.

## Ranking

`sync::mailbox::Mailboxes::evidence` asks the index four things about the
words:

1. **Words**: BM25, the subject weighing 10, the people 5 and the body 1.
   Every word must match, each as the start of a word ("madeira" finds
   "Madeiran"); when that finds too little, mail holding some of the
   words follows, always under mail holding all of them. Each word is
   looked for by its stem (`search::stem`): a plural's or a past tense's
   ending comes off, so "receipts" finds "receipt" and "cancelled" finds
   "canceled"; only endings come off, so the stem is always the start of
   the word, and a few words an ending would turn into another ("united",
   "evening") stay whole. A word whose parts punctuation joins
   ("t-mobile", "lowe's", "amazon.com") stays one term, matched as its
   parts in a row or as one word ("tmobile"); split apart, "t" was
   dropped as too short and "t-mobile" found every message saying
   "mobile". A word the index holds nothing starting with is a slip of
   the keys: it gives way to the index's nearest word starting with the
   same letter (one letter changed, added, dropped or swapped, two in a
   word of seven letters or more), the closest and then the most used
   winning, among words two or more messages hold.
2. **Meaning**: the closest passage of each message to the words, by
   cosine, at or above a floor.
3. **Events**: calendar events whose title, place or notes hold the words.
   Around each one (45 days before to 7 after) the mail that names its
   place or title, the mail its other people sent or got in the ten days
   before it, the mail holding the search's words, and mail close in
   meaning at a lower floor. Closer to the event counts for more.
4. **People**: whether the words name a sender or recipient.

Each list adds `weight / (10 + rank)` to a message (words 1.0, meaning
0.8, events 0.7, a named person one first place), with a small lift for
newer mail. A conversation ranks by its best message. Mail the server
found that the index never saw counts as a tenth place among word
matches.

Words that name someone in the results make a people search: that
person's mail comes first, newest first, then the other word matches, and
nothing joins by meaning or by an event alone.

## Calibration

Measured on 2 December 2026 on a copy of a test machine's store (three Microsoft
365 accounts, 1,093 messages, 714 events), embedded with BGE Small
(`Xenova/bge-small-en-v1.5`) and the passages `embed::passages` makes.

- **Single word, floor 0.61.** For the name of a place, relevant mail (the
  flights there, the hotel, a travel form) scored 0.60 to 0.66, but
  unrelated mail reached 0.59 (a meeting held in that place's time zone)
  and 0.60 for the name of its largest city. One word says little, so the
  floor sits above the noise and the event context brings the rest.
- **Phrase, floor 0.60**, as the private mail search measured on 26 live
  queries. For "hotel reservation" every message at 0.62 or more was a
  hotel, restaurant or trip booking.
- **Near an event, floor 0.55.** Inside an event's window the event says
  what the mail is about; 0.52 let in account notices.

Searches over that store took 40 to 130 ms on a desktop test machine, query embedding
included. The vector scan is brute force; at tens of thousands of
messages it stays under the embedding's cost.

On the same store, the word matches before and after the stems, the
joined words and the slips: "receipts" 74 to 401, "flights" 78 to 246,
"statements" 263 to 936, "cancelled" 73 to 836, a name with a hyphen 1,639
(every message holding its second half) to 148, two misspelled words 0 to
296 and 401.

## Not done

- Older mail, and the text of recent mail not opened yet, is read in on
  Microsoft 365 alone. Gmail and IMAP accounts find it through their
  servers' search, which ranks by date.
- Attachments' file names are not in the index.
- The model is the stock BGE Small. No fine-tuning: a model trained on a
  few thousand messages without judged queries is more likely to overfit
  than to help. The next step that would measurably help is a
  cross-encoder reranker over the top results, measured with this
  calibration's queries.
