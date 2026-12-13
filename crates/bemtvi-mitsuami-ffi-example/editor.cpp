// The editor app of editor.c, in C++ with mitsuami.hpp and the editor's
// mitsuami_btv_editor.hpp: an App that owns the instance, a class per kind of
// node (mimi::EditorBTV is a mimi::GpuSurface), and lambdas for events. Run it:
//
//     crates/bemtvi-mitsuami-ffi-example/run.sh cpp [file]
#include <cstdio>
#include <exception>
#include <mitsuami/mitsuami.hpp>
#include <mitsuami/mitsuami_btv_editor.hpp>

namespace {

int run(const char* file) {
  mimi::App app{{.id = "com.example.MimiEditor", .name = "Editor"},
                mimi::App::printMessage,
                {MIMI_BTV_EDITOR_EXTENSION_NAME}};
  app.onReady([&] {
    const auto window = app.window({.title = "bemtvi in a mimi app",
                                    .size = {.width = 900, .height = 600},
                                    .sizing = mimi::WindowSizing::eFixed});
    // The column has the window's height: the editor has no size of its own and
    // grows into what the column leaves.
    const auto column = window.addColumn(mimi::Layout{}
                                             .gap(mimi::Spacing::eMd)
                                             .padding(mimi::Spacing::eMd)
                                             .height(mimiLengthPercent(100)));
    const auto row = column.addRow(mimi::Layout{}.gap(mimi::Spacing::eSm));
    // A normal editor that reads no config and keeps no history, with the file
    // from the command line, and a host name, which lets its Lua message the
    // app. An extension's kind is made with add<T>.
    const auto editor = column.add<mimi::EditorBTV>(
        mimi::EditorCreateInfoBTV{
            .flags = mimi::EditorCreateFlagBitsBTV::eAutofocusBTV,
            .file = file,
            .hostName = "mimi-example"},
        mimi::Layout{}.grow(1));

    row.addButton("Shout the line").onClicked([editor] {
      editor.runEditorCommand("normal! gUU");
    });
    row.addButton("Count lines").onClicked([editor] {
      // Its arguments are a JSON array, the chunk's `...`.
      editor.executeEditorLua(
          "local buf = ...; return #btv.buf.lines(buf, 0, -1)", "[0]",
          [](const mimi::EditorLuaAnsweredBTVEvent& answer) {
            if (answer.outcome == MIMI_REQUEST_OUTCOME_COMPLETED)
              std::printf("count: %s lines\n", answer.resultJson);
            else if (answer.outcome == MIMI_REQUEST_OUTCOME_FAILED)
              std::printf("count failed: %s\n", answer.message);
          });
    });
    row.addButton("Say hello").onClicked([editor] {
      editor.runEditorCommand(
          "lua btv.host.send('hello', { from = btv.host.name() })");
    });
    // `:qa`: with unsaved changes the editor refuses (E37) and stays.
    row.addButton("Quit").onClicked([editor] { editor.requestEditorQuit(); });

    editor.onEditorMessageReceived(
        [](const mimi::EditorMessageReceivedBTVEvent& message) {
          std::printf("the editor says %s: %s\n", message.name,
                      message.payloadJson);
        });
    // However it quits, the app destroys the window, and the last window going
    // ends the run.
    editor.onEditorExited([window] {
      std::printf("the editor quit\n");
      window.destroy();
    });
    // Closing the window quits the editor now: its exit sequence runs first.
    window.onWindowCloseRequested([editor] { editor.quitEditor(); });
  });
  return app.run();
}

}  // namespace

// NOLINTNEXTLINE(misc-const-correctness): main's parameters are the standard's.
int main(int argc, char** argv) {
  // What it prints shows as it happens, a line at a time.
  std::setvbuf(stdout, nullptr, _IOLBF, 0);
  // A call that fails throws mimi::Error, which names the call and its result.
  try {
    return run(argc > 1 ? argv[1] : nullptr);
  } catch (const std::exception& error) {
    std::fputs(error.what(), stderr);
    std::fputc('\n', stderr);
    return 1;
  }
}
