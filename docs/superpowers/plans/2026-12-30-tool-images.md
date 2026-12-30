# Images in Tool Results Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A picture in the result of an MCP tool or of `read` reaches the model as a picture, and the user sees it.

**Architecture:** A store in `codemason-tools-core` checks, shrinks and saves pictures; a tool names them under `images` in the metadata of its result. The history converter puts them behind the results in the same message, and one function fits each request to its model.

**Tech Stack:** Rust 2024, `image` 0.25, `base64`, `sha2` (all in the workspace), rmcp 3.9, cargo nextest.

**Spec:** `docs/superpowers/specs/2026-12-30-tool-images-design.md`

## Global Constraints

- Input: at most 20 MB and 64 megapixels. Longest side 2,000 pixels. File as sent at most 2 MB. At most 5 pictures in one result, and the newest 5 of tools in a request.
- Stored types: PNG, JPEG, WebP. A GIF becomes a PNG of its first frame.
- Only a file directly inside the store folder is ever sent.
- An MCP result without a picture gives byte for byte the text of today.
- Attached images are not counted and not changed.
- No new workspace dependency, no `unsafe`, no `.unwrap()`/`.expect()` in production code, ASCII only, `///` docs, `cargo fmt` after each edit.
- Tests go in `tests/`, are registered in `tests/all.rs`, write only below `target/temp/`, pass on Windows. No existing assertion is changed without the owner's word.

## Review Focus

- A model without vision after pictures were sent: the next request has no picture (Task 4).
- A provider that refuses a user entry between two tool results: with parallel calls all results come first (Task 3).
- A large picture counted as text by the token estimate would start a compaction: it counts as a picture (Task 4).
- A hook that hides a result: its picture is hidden too (Task 2).
- A picture whose file is gone: the turn goes on, with a note (Task 4).

---

### Task 1: The store

**Files:** create `crates/codemason-tools-core/src/tool_image.rs`, `crates/codemason-tools-core/tests/test_tool_image.rs`; modify `lib.rs`, `Cargo.toml` (`image` with `jpeg`, `gif`, `webp`; `base64`; `sha2`), `tests/all.rs`.

**Produces:**
```rust
pub const MAX_IMAGES_PER_RESULT: usize = 5;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolImage { pub path: PathBuf, pub mime_type: String, pub width: u32, pub height: u32 }
pub fn image_format(bytes: &[u8]) -> Option<image::ImageFormat>;       // PNG, JPEG, GIF, WebP only
pub fn store_root() -> Option<PathBuf>;                                // data_dir()/codemason/tool_images
#[doc(hidden)] pub fn set_store_root_override(root: PathBuf);          // OnceLock
pub fn store_image(bytes: &[u8]) -> Result<ToolImage>;                 // blocking
pub fn images_of(metadata: Option<&Value>) -> Vec<ToolImage>;          // only those inside the store
pub fn note(image: &ToolImage) -> String;                              // "image/png, 800x600"
pub fn prune(keep: &HashSet<PathBuf>, min_age: Duration) -> io::Result<usize>;
```

- [ ] **Step 1: Failing tests.** `a_small_png_is_kept_as_it_is` (stored bytes equal, name is the hash, twice gives one file); `a_large_picture_is_made_smaller` (3000x1500 gives 2000x1000); `a_heavy_picture_becomes_a_jpeg_under_the_limit` (noise PNG, file <= 2 MB); `a_gif_becomes_a_png`; `what_is_no_picture_is_refused` (text, cut PNG, 21 MB, header with 10000x10000 pixels: each an error, nothing stored); `a_path_outside_the_store_is_ignored` (absolute path, `..`, symlink in the store on Unix); `only_unnamed_old_files_are_pruned`.
- [ ] **Step 2:** `cargo nextest run -p codemason-tools-core -E 'test(test_tool_image::)'`. Expected: does not compile, `tool_image` missing.
- [ ] **Step 3: Implement.** Set `image::Limits` before decoding. Shrink by quality 85, then by size, until it fits. Write to a temporary name, then rename. Folder and files only for the user (0700, 0600) on Unix.
- [ ] **Step 4:** the same command. Expected: all pass.
- [ ] **Step 5:** commit `feat(tools): a store for the pictures of tool results`.

### Task 2: MCP tools and `read` give pictures

**Files:** modify `crates/codemason-agent/src/tool/mcp_tool.rs` (`execute`), `crates/codemason-tools-core/src/read.rs` (`execute`, before `cached_read`; description of the tool); tests `crates/codemason-agent/tests/test_mcp_tool_images.rs`, `crates/codemason-tools-core/tests/test_read_image.rs`, `crates/codemason-agent/tests/test_tool_images.rs`.

**Consumes:** Task 1. **Produces:** metadata `{ "content": <text>, "images": [ToolImage] }` on a result with pictures; `pub fn split_images(result: &Value) -> (String, Vec<ToolImage>)` in `mcp_tool.rs`.

- [ ] **Step 1: Failing tests.** MCP over the HTTP test server of `test_mcp_http_transport.rs`: `a_picture_is_taken_out_of_the_text` (text part kept, `data` replaced by the note, one entry in `images`); `a_result_without_a_picture_is_unchanged` (equal to `to_string_pretty` of the value); `broken_data_becomes_a_note`; `the_sixth_picture_becomes_a_note`. `read`: `each_type_gives_a_picture`; `the_bytes_decide_not_the_name` (PNG named `.txt`; text named `.png` is read as text); `outside_the_allowed_folders_is_refused`; `a_later_change_keeps_the_picture`. Through a turn with `support/agent_turn.rs`: `a_hook_that_replaces_the_result_removes_the_picture`; `a_deny_rule_of_read_holds_for_a_picture`.
- [ ] **Step 2:** run the three modules. Expected: they fail, `images` is missing or `read` reports invalid UTF-8.
- [ ] **Step 3: Implement.** Store in `spawn_blocking`. `read` looks at the first 16 bytes, returns `Image <path>: <note>` as text and does not use the text cache.
- [ ] **Step 4:** run them again, and `-E 'test(mcp) + test(read)'` in both crates. Expected: pass.
- [ ] **Step 5:** commit `feat(tools): MCP tools and read give pictures`.

### Task 3: The request formats

**Files:** modify `crates/codemason-llm/src/providers/wire/encode.rs` (OpenAI chat, native Ollama), `router_client.rs` (`message_is_tool_results`, choice of a continued turn); tests in `test_wire_encode_message.rs`, `test_ollama_cloud_image_handling.rs`, the router's test file.

**Produces:** a user message `[ToolResult.., Text, ImageUrl, ..]` is valid input for each format.

- [ ] **Step 1: Failing tests.** `results_come_first_then_the_pictures` for each of the six formats: two results, then a label and a picture; OpenAI chat gives `tool, tool, user`, Ollama `tool, tool, user` with `images`, the others one message in that order. `a_text_beside_results_is_not_lost` (OpenAI chat drops the guidance of hooks today). Router: `results_with_a_picture_are_no_new_prompt`; `a_continued_turn_with_a_picture_goes_to_a_model_with_vision`.
- [ ] **Step 2:** run them. Expected: the OpenAI chat, Ollama and router cases fail.
- [ ] **Step 3: Implement.** In both encoders the text and pictures of a message with results become one user entry after them. `message_is_tool_results` holds when the message has a result at all.
- [ ] **Step 4:** `cargo nextest run -p codemason-llm`. Expected: pass. If an existing test pins the lost text or the old order, stop and ask the owner.
- [ ] **Step 5:** commit `fix(llm): text and pictures beside tool results reach every provider`.

### Task 4: The conversation sends them

**Files:** modify `crates/codemason-agent/src/session/history.rs`, `processor.rs` (~8037), `loop_steps.rs` (~1116 and ~1279), `compaction/convert.rs`, `compaction/estimator.rs`; tests in `test_tool_images.rs`.

**Consumes:** `images_of`, `note`. **Produces:**
```rust
/// Label and picture for each image of a result, or a note where the file is gone.
pub(crate) async fn tool_image_parts(tool: &str, metadata: Option<&Value>) -> Vec<ContentPart>;
/// Keeps the newest 5 pictures that stand beside tool results; older ones become text.
pub(crate) fn drop_old_tool_images(messages: &mut [ChatMessage]);
/// Turns every picture beside tool results into text, for a model without vision.
pub(crate) fn without_tool_images(messages: &[ChatMessage]) -> Option<Vec<ChatMessage>>;
```

- [ ] **Step 1: Failing tests,** each looking at the `ChatRequest`s of a scripted model: `the_next_request_has_the_picture` (after the result, with its label); `after_a_restart_it_is_still_sent` (history read from the database); `a_model_without_vision_gets_text`; `a_change_of_model_decides_again`; `an_unknown_model_gets_the_picture`; `the_sixth_picture_becomes_text`; `an_attached_image_is_not_counted`; `a_missing_file_does_not_stop_the_turn`; `a_picture_counts_as_a_picture_in_the_estimate` (`IMAGE_TOKEN_ESTIMATE`, not the length of its data); `a_compaction_names_the_picture`.
- [ ] **Step 2:** run them. Expected: they fail, no `ImageUrl` in the request.
- [ ] **Step 3: Implement.** The turn (`processor.rs`) and the history build use the same function. In a message, all results come before the first picture. A full build of the history reads only the files of the newest 5. Vision comes from `ProviderRegistry::resolve_model` for the model of the attempt; only a clear "no" removes pictures, and the router counts as "yes".
- [ ] **Step 4:** run them, and `-E 'test(history) + test(compaction) + test(estimat)'`. Expected: pass.
- [ ] **Step 5:** commit `feat(agent): the model sees the pictures of tool results`.

### Task 5: Local Ollama says which models see

**Files:** modify `crates/codemason-llm/src/providers/ollama.rs` (`list_ollama_models`), `ollama_cloud.rs` (share `OllamaShowResponse`); test in `test_ollama_shared.rs`.

- [ ] **Step 1: Failing test** with a local HTTP server: `a_local_model_says_whether_it_sees` (`/api/show` with `"capabilities": ["vision"]` gives `vision: true`, without it `false`); `a_server_without_show_still_lists_its_models`.
- [ ] **Step 2:** run. Expected: `vision` is `false`.
- [ ] **Step 3: Implement.** One request for each model, 5 seconds at most, eight at a time. An error gives `false`, as today.
- [ ] **Step 4:** `-E 'test(ollama)'`. Expected: pass.
- [ ] **Step 5:** commit `fix(llm): a local Ollama model says whether it sees pictures`.

### Task 6: The transcript, the sweep and the documents

**Files:** modify `crates/codemason-app-core/src/message_blocks.rs` (`message_to_blocks_with_view`), `clipboard.rs` (~489, the sweep at the start), `app/sessions.rs` and `app/project_delete.rs` (sweep after a deletion), `crates/codemason-storage/src/storage.rs` (`referenced_attachment_paths` also returns the paths under `images` of a tool call); SPEC.md, QUICKSTART.md, CHANGELOG.md, `docs/howtos/` (MCP, permissions), VISUALWORKFLOW.md (finding 3, table of phases).

- [ ] **Step 1: Failing tests.** `a_tool_call_shows_its_picture` (a `TranscriptBlock::Image` right after the `Tool` block, also after a restart); `a_picture_outside_the_store_is_not_shown`; `the_pictures_of_a_tool_call_are_named` (storage); `a_deleted_session_loses_its_pictures`; `a_copy_of_the_session_keeps_them`.
- [ ] **Step 2:** run. Expected: they fail.
- [ ] **Step 3: Implement.** The sweep runs in the background, with an age of one hour.
- [ ] **Step 4:** run them, and `-E 'test(message) + test(delete) + test(clipboard)'`. Expected: pass.
- [ ] **Step 5:** documents: what is sent to whom, the limits, the known limits of the design. `python3 scripts/check-doc-links.py`.
- [ ] **Step 6:** commit `feat(app): the transcript shows the pictures of tool results`, and the documents.

## The complete check

Two groups at the same time, output into files: `cargo nextest run --workspace --no-fail-fast`, then clippy; and the dead-code lint and rustdoc in `target/deadcode`. Then `cargo test --doc` for the changed crates, all `scripts/check-*.sh`, `cargo fmt --check`. After it one fresh reviewer for the whole branch, and the owner's trial: `read` on a picture with a model that sees, and with one that does not.
