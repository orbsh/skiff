/* The API-version handshake.
 *
 * Since CEF 133, libcef asks the *client* which API version it was built against by calling this
 * symbol, and rejects every object it is handed when the answer is negative — the symptom is
 * `CefApp_0_CToCpp called with invalid version -1` or the same message for `CefClient`, `CefTask`, and
 * so on. On Windows and macOS that answer comes from `libcef_dll_wrapper`; on Linux cef-dll-sys does
 * not build the wrapper (it only copies the distribution and links `-lcef`), so libcef's own fallback
 * answers -1 and nothing works.
 *
 * The value must be the distribution's `CEF_API_VERSION_LAST`, which build.rs reads out of the
 * distribution's own header and passes in. The symbol has to be exported from the executable
 * (`-Wl,--export-dynamic`) because libcef resolves it at run time.
 */
int cef_api_version(void) {
  return CEF_API_VERSION_LAST_VALUE;
}
