/* An editor in a window, with buttons that drive it and a terminal that hears
   from it: bemtvi's mimi extension, MIMI_BTV_editor, with mitsuami's C helpers
   (`mitsuami_helpers.h`, and the editor's `mitsuami_btv_editor_helpers.h`).
   The same app on the bare API is editor_raw.c, and in C++ editor.cpp. Run it:

       crates/bemtvi-mitsuami-ffi-example/run.sh c [file]

   1. Type in the editor; "Shout the line" upper-cases the cursor's line
      (an ex command, `normal! gUU`).
   2. "Count lines" runs Lua in the editor and prints its answer.
   3. "Say hello" has the editor's Lua send the app a message (`btv.host.send`).
   4. "Quit" asks the editor to quit (`:qa`): with unsaved changes it refuses
      (E37) and stays. Closing the window quits it now (`:qall!`). Either way
   the editor says it exited, and the app destroys the window, ending the run.
 */
#include <mitsuami/mitsuami_btv_editor_helpers.h>
#include <mitsuami/mitsuami_helpers.h>
#include <stdio.h>
#include <string.h>

typedef struct App {
  MimiInstance instance;
  const char* file;
  MimiNode window;
  MimiNode editor;
} App;

static void build(App* app) {
  app->window =
      mimiWindow(app->instance, "bemtvi in a mimi app", .size = {900, 600},
                 /* Its own size, not its content's: the editor has none. */
                 .sizing = MIMI_WINDOW_SIZING_FIXED);
  MimiNode column =
      mimiColumn(app->window, .gap = mimiLengthSpacing(MIMI_SPACING_MD),
                 .padding = mimiEdgesAll(mimiLengthSpacing(MIMI_SPACING_MD)),
                 /* The window's height: the editor has no size of its own and
                    grows into what the column leaves. */
                 .height = mimiLengthPercent(100));
  MimiNode row = mimiRow(column, .gap = mimiLengthSpacing(MIMI_SPACING_SM));
  /* Each button's events carry its action. */
  mimiButton(row, "Shout the line", "shout");
  mimiButton(row, "Count lines", "count");
  mimiButton(row, "Say hello", "hello");
  mimiButton(row, "Quit", "quit");
  /* A normal editor that reads no config and keeps no history (no flags), with
     the file from the command line if there is one, and a host name, which
     lets its Lua message the app. It takes what the column has left. */
  app->editor =
      mimiEditorBTV(column, .userData = "the editor", .file = app->file,
                    .hostName = "mimi-example",
                    .flags = MIMI_EDITOR_CREATE_AUTOFOCUS_BIT_BTV, .grow = 1);
}

static void clicked(App* app, const char* action) {
  if (strcmp(action, "shout") == 0)
    mimiRunEditorCommandBTV(app->editor, "normal! gUU");
  else if (strcmp(action, "count") == 0)
    /* Its arguments are a JSON array, the chunk's `...`. */
    mimiExecuteEditorLuaBTV(
        app->editor, "local buf = ...; return #btv.buf.lines(buf, 0, -1)",
        "[0]", "count", NULL);
  else if (strcmp(action, "hello") == 0)
    mimiRunEditorCommandBTV(
        app->editor, "lua btv.host.send('hello', { from = btv.host.name() })");
  else if (strcmp(action, "quit") == 0)
    mimiRequestEditorQuitBTV(app->editor);
}

static void on_event(const MimiEventDataBaseHeader* event, void* userData) {
  App* app = userData;
  if (mimiEventAsInstanceReady(event)) {
    build(app);
    return;
  }
  const MimiEventDataClicked* click = mimiEventAsClicked(event);
  if (click) {
    if (click->nodeUserData) clicked(app, click->nodeUserData);
    return;
  }
  const MimiEventDataEditorMessageReceivedBTV* message =
      mimiEventAsEditorMessageReceivedBTV(event);
  if (message) {
    printf("%s says %s: %s\n", (const char*)message->nodeUserData,
           message->name, message->payloadJson);
    return;
  }
  const MimiEventDataEditorLuaAnsweredBTV* answer =
      mimiEventAsEditorLuaAnsweredBTV(event);
  if (answer) {
    if (answer->outcome == MIMI_REQUEST_OUTCOME_COMPLETED)
      printf("%s: %s lines\n", (const char*)answer->userData,
             answer->resultJson);
    else if (answer->outcome == MIMI_REQUEST_OUTCOME_FAILED)
      printf("%s failed: %s\n", (const char*)answer->userData, answer->message);
    return;
  }
  if (mimiEventAsWindowCloseRequested(event)) {
    /* Quit now: its exit sequence runs, then it says it exited. */
    if (MIMI_FAILED(mimiQuitEditorBTV(app->editor)))
      mimiDestroyNode(app->window);
    return;
  }
  if (mimiEventAsEditorExitedBTV(event)) {
    printf("the editor quit\n");
    /* The last window going ends the run. */
    mimiDestroyNode(app->window);
  }
}

static void on_message(MimiDebugMessageSeverityFlags severity,
                       const MimiDebugMessengerCallbackData* data,
                       void* userData) {
  (void)severity;
  (void)userData;
  fputs("mitsuami: ", stderr);
  fputs(data->functionName, stderr);
  fputs(": ", stderr);
  fputs(data->message, stderr);
  fputc('\n', stderr);
}

int main(int argc, char** argv) {
  /* What it prints shows as it happens, a line at a time. */
  setvbuf(stdout, NULL, _IOLBF, 0);
  App app = {0};
  app.file = argc > 1 ? argv[1] : NULL;
  MimiDebugMessengerCreateInfo messenger = {
      .type = MIMI_TYPE_DEBUG_MESSENGER_CREATE_INFO,
      .pfnUserCallback = on_message,
  };
  const char* extensions[] = {MIMI_BTV_EDITOR_EXTENSION_NAME};
  MimiInstanceCreateInfo info = {
      .type = MIMI_TYPE_INSTANCE_CREATE_INFO,
      .next = &messenger,
      .applicationInfo = {.id = "com.example.MimiEditor",
                          .name = "Editor",
                          .apiVersion = MIMI_CURRENT_API_VERSION},
      .enabledExtensionCount = 1,
      .enabledExtensionNames = extensions,
      .pfnEventCallback = on_event,
      .userData = &app,
  };
  MimiResult result = mimiCreateInstance(&info, &app.instance);
  if (MIMI_SUCCEEDED(result)) result = mimiRunInstance(app.instance);
  mimiDestroyInstance(app.instance);
  if (MIMI_FAILED(result)) {
    char name[MIMI_MAX_RESULT_STRING_SIZE];
    mimiResultToString(result, name);
    fputs("mitsuami: ", stderr);
    fputs(name, stderr);
    fputc('\n', stderr);
    return 1;
  }
  return 0;
}
