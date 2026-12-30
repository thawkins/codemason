# Images in tool results

Date: 2026-12-30. Status: approved by the owner, and the three points that changed
while the plan was written (marked *changed*) with the plan. Part of phase 5 of
[VISUALWORKFLOW.md](../../plans/VISUALWORKFLOW.md) (6.5, point 1).

## Why

A tool result is text only. An image of an MCP tool reaches the model as cut base64 text, and
`read` fails on an image file. The tool to look at windows (`DESK`) needs results that carry a
picture. The owner chose scope B: MCP tools, and `read`.

## Goals

- A model that accepts images sees the picture of a tool result.
- Any other model gets a line of text instead: type, size in pixels, and that it cannot see it.
- The user sees the picture in the transcript.
- Any tool can return pictures later, without a change to the others.

**Not part of it:** the `DESK` tool, audio and video, pictures from `http_request` or
`webfetch`, SVG (stays text for `read`), pictures made by the model.

## Approaches

| Approach | For | Against |
| --- | --- | --- |
| **Picture after the results, in the same message** (chosen) | One way for all providers; it is how attached images travel | The provider sees it beside the result, not inside it |
| Picture inside the result, where the provider allows it | Exact place | Code for each provider, and the others need the first way too |
| A user message of its own | No change to encoders | Two user messages in a row, which some providers refuse |

## How it works

1. **The tool** hands the bytes to an image store and puts the entries into the metadata of its
   result: `"images": [{ "path", "mime_type", "width", "height" }]`. The type `ToolOutput` stays
   as it is.
2. **The store** keeps the file beside the database, `tool_images/<hash>.<ext>`, not in
   the project. (Not the older data folder: with a second profile, the sweep of one would remove
   the pictures of the other.) The database keeps the path only. *Changed:* one folder for all sessions, because
   a copied session (Fork) uses the same pictures. A sweep at the start of the app and after a
   deletion removes the files that no message names and that are older than an hour.
   `read` stores a copy, so that a later change of the file does not change the conversation.
3. **MCP:** a result without an image gives the same text as today. In one with an image, each
   `data` is replaced by a short note, and the rest stays.
4. **`read`:** PNG, JPEG, GIF and WebP are told by their first bytes, not by their name. The
   path checks and the `read` rules come first, as for text. *Changed:* a GIF is stored as a PNG
   of its first frame, because Gemini takes no GIF.
5. **The request:** the pictures follow the tool results in the same message, each with a line
   that names its tool and call. The OpenAI chat and Ollama formats drop a picture beside a result
   today; there it becomes a user entry after all the results.
6. **Which model:** decided for each request, so it also holds after a change of model. A
   picture is left out only if the catalogue says that the model has no vision. Local Ollama
   always says so today: the app asks it (`/api/show`), as it does for Ollama Cloud.
7. **The model router** treats a message with results and their pictures as results, so it does
   not classify it as a new prompt. It has to choose a model that accepts images.
8. **The transcript** shows the picture under the tool call, with the block of an attached one.

## Limits (my calls)

| What | Value | Over it |
| --- | --- | --- |
| Input | 20 MB, 64 megapixels | A note in the text, no picture |
| Longest side | 2,000 pixels | Made smaller |
| File as sent | 2 MB (*changed* from 3 MB: five of them must fit in the 20 MB that Gemini takes) | Made smaller, as JPEG |
| Pictures in one result | 5 | The rest become notes |
| Pictures sent with a request | The newest 5 of tools | Older ones become a line of text that says so |

The sizes were checked against the documents of Anthropic, OpenAI and Google on 2026-12-30. Attached images are not
counted and not changed.

## Safety

- Only files inside the store are sent. A path from elsewhere in `images`, such as from a hook or
  a plugin, is ignored: otherwise it could send any file of the user.
- The bytes are decoded before they are stored. What is not an image becomes a note.
- A hook that replaces the result also removes the picture, unless it returns `images` itself.
  Hooks still get the text of the result.
- A picture is content from outside, like the text of a result. It grants nothing.
- As with text, the picture goes to the provider of the model. The documents say so.

## Known limits

- With a container or remote backend, `read` works there and returns text only: no picture.
- Ollama Cloud takes pictures only in the newest message, so a model there sees a picture once.
- An ACP agent runs its own tools; nothing changes there.
- After a compaction the pictures are gone; the summary names them.

## Tests

Each is seen to fail first: a scripted MCP server with an image, with text and image, with broken
data and with too much of it; `read` for each type, for a wrong extension and outside the allowed
folders; each request format; a model without vision; a change of model; the sixth picture; a path
outside the store; a replaced result; a deleted session; the transcript block; a reopened session.
No test needs a real model. The owner tries it with one.

## Documents

SPEC.md, QUICKSTART.md, CHANGELOG.md, the MCP how-to, and VISUALWORKFLOW.md (finding 3).

## New dependency

None new in the workspace: `image` is there already. The crate that holds the store uses it too,
with JPEG, GIF and WebP.
