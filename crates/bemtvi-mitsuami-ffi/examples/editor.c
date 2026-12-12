/* An editor in a window, with buttons that drive it and a terminal that hears
   from it: bemtvi's mimi extension, MIMI_BTV_editor, start to end.
   `run-editor.sh` (beside this file) builds a library with mitsuami's C API and
   the extension in it, compiles this against it, and runs it:

       crates/bemtvi-mitsuami-ffi/examples/run-editor.sh [file]

   1. Type in the editor; "Shout the line" upper-cases the cursor's line
      (an ex command, `normal! gUU`).
   2. "Count lines" runs Lua in the editor and prints its answer, a request
      answered by MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV.
   3. "Say hello" has the editor's Lua send the app a message
      (`btv.host.send`), printed as it arrives.
   4. "Quit" asks the editor to quit (`:qa`): with unsaved changes it refuses
      (E37) and stays. Closing the window quits it now (`:qall!`). Either way
      MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV arrives, and the app destroys the
      window, which ends the run. */
#include <stdio.h>
#include <string.h>

#include <mitsuami/mitsuami.h>
#include <mitsuami/mitsuami_btv_editor.h>

typedef struct App {
    MimiInstance instance;
    const char *file;
    MimiNode window;
    MimiNode editor;
} App;

static void button(App *app, MimiNode parent, const char *text, const char *action)
{
    MimiNode made;
    /* Its events carry `action`, to tell the buttons apart. */
    MimiNodeCreateInfo info = {
        .type = MIMI_TYPE_NODE_CREATE_INFO,
        .kind = MIMI_NODE_KIND_BUTTON,
        .parent = parent,
        .text = text,
        .userData = (void *)action,
    };
    mimiCreateNode(app->instance, &info, &made);
}

static void build(App *app)
{
    MimiWindowCreateInfo window_info = {
        .type = MIMI_TYPE_WINDOW_CREATE_INFO,
        .title = "bemtvi in a mimi app",
        .size = {900, 600},
    };
    mimiCreateWindow(app->instance, &window_info, &app->window);

    MimiLayoutInfo column_layout = {
        .type = MIMI_TYPE_LAYOUT_INFO,
        .mask = MIMI_LAYOUT_GAP_BIT | MIMI_LAYOUT_PADDING_BIT,
        .gap = mimiLengthSpacing(MIMI_SPACING_MD),
        .padding = mimiEdgesAll(mimiLengthSpacing(MIMI_SPACING_MD)),
    };
    MimiNodeCreateInfo column_info = {
        .type = MIMI_TYPE_NODE_CREATE_INFO,
        .next = &column_layout,
        .kind = MIMI_NODE_KIND_CONTAINER,
        .parent = app->window,
    };
    MimiNode column;
    mimiCreateNode(app->instance, &column_info, &column);

    MimiLayoutInfo row_layout = {
        .type = MIMI_TYPE_LAYOUT_INFO,
        .mask = MIMI_LAYOUT_DIRECTION_BIT | MIMI_LAYOUT_GAP_BIT,
        .direction = MIMI_LAYOUT_DIRECTION_ROW,
        .gap = mimiLengthSpacing(MIMI_SPACING_SM),
    };
    MimiNodeCreateInfo row_info = {
        .type = MIMI_TYPE_NODE_CREATE_INFO,
        .next = &row_layout,
        .kind = MIMI_NODE_KIND_CONTAINER,
        .parent = column,
    };
    MimiNode row;
    mimiCreateNode(app->instance, &row_info, &row);
    button(app, row, "Shout the line", "shout");
    button(app, row, "Count lines", "count");
    button(app, row, "Say hello", "hello");
    button(app, row, "Quit", "quit");

    /* The editor: a normal one that reads no config and keeps no history
       (no flags), with the file from the command line if there is one, and a
       host name, which lets its Lua message the app. */
    MimiEditorCreateInfoBTV editor_info = {
        .type = MIMI_TYPE_EDITOR_CREATE_INFO_BTV,
        .parent = column,
        .userData = "the editor",
        .flags = MIMI_EDITOR_CREATE_AUTOFOCUS_BIT_BTV,
        .file = app->file,
        .hostName = "mimi-example",
    };
    MimiResult result = mimiCreateEditorBTV(app->instance, &editor_info, &app->editor);
    if (MIMI_FAILED(result))
        return; /* The messenger said why; the window shows without it. */
    /* It takes what the column has left. */
    MimiLayoutInfo grow = {.type = MIMI_TYPE_LAYOUT_INFO, .mask = MIMI_LAYOUT_GROW_BIT, .grow = 1};
    mimiSetLayout(app->editor, &grow);
}

static void clicked(App *app, const char *action)
{
    if (strcmp(action, "shout") == 0) {
        mimiRunEditorCommandBTV(app->editor, "normal! gUU");
    } else if (strcmp(action, "count") == 0) {
        /* Its arguments are a JSON array, the chunk's `...`. */
        mimiExecuteEditorLuaBTV(app->editor, "local buf = ...; return #btv.buf.lines(buf, 0, -1)", "[0]",
                                "count", NULL);
    } else if (strcmp(action, "hello") == 0) {
        mimiRunEditorCommandBTV(app->editor, "lua btv.host.send('hello', { from = btv.host.name() })");
    } else if (strcmp(action, "quit") == 0) {
        mimiRequestEditorQuitBTV(app->editor);
    }
}

static void on_event(const MimiEventDataBaseHeader *event, void *userData)
{
    App *app = userData;
    /* On the number: an extension's event types aren't in the core's
       MimiStructureType enum, which -Wswitch would hold the cases to. */
    switch ((int32_t)event->type) {
    case MIMI_TYPE_EVENT_DATA_INSTANCE_READY:
        build(app);
        break;
    case MIMI_TYPE_EVENT_DATA_CLICKED: {
        const MimiEventDataNodeHeader *e = (const MimiEventDataNodeHeader *)event;
        if (e->nodeUserData)
            clicked(app, e->nodeUserData);
        break;
    }
    case MIMI_TYPE_EVENT_DATA_EDITOR_MESSAGE_RECEIVED_BTV: {
        const MimiEventDataEditorMessageReceivedBTV *e = (const MimiEventDataEditorMessageReceivedBTV *)event;
        printf("%s says %s: %s\n", (const char *)e->nodeUserData, e->name, e->payloadJson);
        break;
    }
    case MIMI_TYPE_EVENT_DATA_EDITOR_LUA_ANSWERED_BTV: {
        const MimiEventDataEditorLuaAnsweredBTV *e = (const MimiEventDataEditorLuaAnsweredBTV *)event;
        if (e->outcome == MIMI_REQUEST_OUTCOME_COMPLETED)
            printf("%s: %s lines\n", (const char *)e->userData, e->resultJson);
        else if (e->outcome == MIMI_REQUEST_OUTCOME_FAILED)
            printf("%s failed: %s\n", (const char *)e->userData, e->message);
        break;
    }
    case MIMI_TYPE_EVENT_DATA_WINDOW_CLOSE_REQUESTED:
        /* Quit now: its exit sequence runs, then EXITED comes. */
        if (MIMI_FAILED(mimiQuitEditorBTV(app->editor)))
            mimiDestroyNode(app->window);
        break;
    case MIMI_TYPE_EVENT_DATA_EDITOR_EXITED_BTV:
        printf("the editor quit\n");
        /* The last window going ends the run. */
        mimiDestroyNode(app->window);
        break;
    default:
        break;
    }
    fflush(stdout);
}

/* Why a call failed: the library says so here, while the call returns its
   code. */
static void on_message(MimiDebugMessageSeverityFlags severity, const MimiDebugMessengerCallbackData *data, void *userData)
{
    (void)severity;
    (void)userData;
    fprintf(stderr, "mitsuami: %s: %s\n", data->functionName, data->message);
}

int main(int argc, char **argv)
{
    App app = {0};
    app.file = argc > 1 ? argv[1] : NULL;
    MimiDebugMessengerCreateInfo messenger = {
        .type = MIMI_TYPE_DEBUG_MESSENGER_CREATE_INFO,
        .pfnUserCallback = on_message,
    };
    const char *extensions[] = {MIMI_BTV_EDITOR_EXTENSION_NAME};
    MimiInstanceCreateInfo info = {
        .type = MIMI_TYPE_INSTANCE_CREATE_INFO,
        .next = &messenger,
        .applicationInfo = {.id = "com.example.MimiEditor", .name = "Editor", .apiVersion = MIMI_CURRENT_API_VERSION},
        .enabledExtensionCount = 1,
        .enabledExtensionNames = extensions,
        .pfnEventCallback = on_event,
        .userData = &app,
    };
    MimiResult result = mimiCreateInstance(&info, &app.instance);
    if (MIMI_SUCCEEDED(result))
        result = mimiRunInstance(app.instance);
    mimiDestroyInstance(app.instance);
    if (MIMI_FAILED(result)) {
        char name[MIMI_MAX_RESULT_STRING_SIZE];
        mimiResultToString(result, name);
        fprintf(stderr, "mitsuami: %s\n", name);
        return 1;
    }
    return 0;
}
