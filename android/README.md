# Android bootstrap

Independent Android shell. Signed CI releases use android-latest with EvoHime-Android.apk and latest.json. The app reads metadata directly, with GitHub API fallback. CI compares the signing certificate with the previous published APK and verifies uploaded files before removing old Android releases and tags. Windows releases are untouched. Keep signing secrets unchanged. Increment versionCode and versionName together. Versions before 0.0.5 require manual migration to the stable release.

The Android chat uses the Android system trust store through rustls-platform-verifier. Its Gradle companion version must match `rustls-platform-verifier-android` in `native/Cargo.lock`; the native bridge initializes it from the application context before enabling chat. The AAR does not declare the Kotlin standard library transitively, so the app includes it explicitly.

0.0.6 adds an ARM64 JNI diagnostic bridge to the existing evohime-local-storage crate. It opens the shared schema in app-private storage and verifies the schema version and events table. Full Core runtime, Hive and React UI are not yet connected. CI builds the native library and runs the host storage smoke test.

0.0.7 links the actual evohime-core library and exercises EventJournal startup and restart recovery on a dedicated Rust thread. This is a bounded startup probe, not a persistent Core service; model execution and Hive remain disconnected.

0.0.8 keeps the journal runtime alive in the Android process, with explicit start/stop and shared recovery and retention tasks. Android may terminate the process; no foreground service or full agent runtime is provided yet.

0.0.9 initializes the shared HoneycombEngine and its private single-writer Hive database in the Android worker. No watched repositories or model dispatch are enabled. The reported count is persisted city agents, not active Core tasks. The observation daemon and Core coordinator transport remain future integration work.

0.0.12 adds a single-turn JNI provider probe/chat using the shared LiteRouter adapter, with Android Keystore encrypted credentials. It does not yet use Core task dispatch or persist conversation history.

0.0.13 shows whether the LiteRouter key is saved, loads the model catalog from the authenticated API, and filters models by LiteRouter's `:free` identifier suffix. Models without that suffix appear in the paid filter.

0.0.29 opens a scrollable Eva home with the existing app emblem, grouped project/chat catalog and explicit creation actions. Chat history loads only on opening a conversation. Back and the Eva tab return to the catalog; stored chat IDs, Rust history, provider configuration and automatic Core lifecycle remain unchanged.

0.0.30 adds project and conversation renaming without changing IDs or Rust history. Unsent drafts are isolated by conversation ID in activity memory while navigating the catalog; they are not persisted to disk and do not survive activity recreation.

0.0.31 refreshes the native Android shell with shared gradient surfaces, vector section icons, primary/secondary button hierarchy, clearer status and navigation, and themed model selectors. The background uses cached gradient shaders rather than live blur. No chat, credential storage, or Core lifecycle contracts change.

0.0.32 creates unnamed conversations immediately. After a successful turn, a separate non-persistent request to the same provider and model uses the first user message to generate a title. The result only fills an unnamed catalog entry, never changes manual names or chat IDs, and a failed title request can retry on a subsequent successful turn.

0.0.33 displays outgoing messages immediately, clears the composer only on enqueue, and processes a bounded in-memory FIFO (20 messages including the active turn) in the selected conversation. The provider and model are captured per message. A failed turn pauses the queue; retry uses the same turn ID, and cancelling a paused queue reloads durable history. Pending messages are not persisted across Activity recreation or process death. Chat switching is blocked while the queue is pending. Successful replies are inserted in turn order without reloading the history or overwriting newer drafts. CommonMark formatting applies only to assistant messages; raw HTML and links remain inert, and user messages remain plain text.

0.0.34 adds a shared chat actions menu for overflow and long press, per-project collapsible archives with persisted flags, restore, and confirmed deletion. Native deletion is scoped to the validated Android chat ID and android-local workspace, with SQLite foreign-key cascades for its conversation journal. Empty catalogs stay empty after restart; unrelated projects and conversations remain untouched. Chat management stays unavailable while the message queue is active. Archived chats are restored before opening. Deletion is logical SQLite deletion, not a forensic secure erase of database backups or provider-side data.

0.0.35 exposes the existing provider/catalog selection in the chat composer, with search, free/paid filters, per-provider saved model and persistent global reasoning preference. Each queued message freezes provider, model and reasoning effort. The Rust bridge passes the effort through the shared gateway ChatRequestOptions; unsupported parameters retain existing adapter fallback behavior (DeepSeek uses enabled/disabled thinking). Automatic naming stays on its existing default effort and does not inherit the chat effort.

0.0.36 saves unsent composer drafts in a dedicated app-private SharedPreferences file, keyed by immutable chat ID. The hidden composer cannot overwrite a saved draft when navigating the catalog. Enqueue and confirmed chat deletion clear only that chat’s draft. A visible conversation is restored from Activity saved state only if its ID still matches the catalog; fresh launches still open the home catalog. Drafts are indicated in the catalog and history can be refreshed manually. Pending send-queue items remain in memory; if Activity recreation interrupts a queue, the UI warns the user to check history rather than automatically resending a potentially completed request.

0.0.37 replaces composer selection dialogs with a single inline panel inside the chat body, anchored above the composer. The chat header replaces the redundant global header while a conversation is visible; bottom navigation hides when the Android 30+ IME is visible. The selector panel is bounded by the available chat-body height and scrolls its options. Provider choices expose missing-key setup inline, model catalog loading and retry stay in the selector, free/paid/all chips and case-insensitive search preserve exact provider model IDs, and reasoning choices retain the existing stored effort. Selecting an option, sending, leaving the chat, tapping the active chip, or Back closes the selector. No changes to the Rust chat or queue contracts.
