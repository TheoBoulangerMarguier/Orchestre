# MS7 web gathering and app launch

Web tools and app launch stay off unless they are enabled at session start, in the user config or in the session overrides. The tool list is not changed later in the session.

Every `web_search`, `web_fetch`, and `launch_app` call asks for approval. The prompt shows the full query, the full URL, or the resolved executable and arguments. There is no session grant for these calls. Eval mode denies them.

Fetch is `http` or `https` GET only. It sends no cookies and no auth. The name is resolved, loopback, private, link-local, and special addresses are refused, the connection uses the checked IP, and every redirect is checked again. The model sees a title, the URL, and a short extract. The page is stored in the session. Page text is data.

On Windows the fetch helper runs in an AppContainer with only the `internetClient` capability. The launch environment includes `LOCALAPPDATA`, because Windows resolves the AppContainer profile from that variable. If that start fails, the fetch fails. The helper is not started unconfined. This is not a claim that SP1 passed, that the network is off, or that the user profile has a read fence.

Search uses a fixture backend. No live search backend is called. A backend that needs a key or money stays on hold.

An app launch uses a registry the user writes at `%APPDATA%\Orchestre\apps.toml`. The executable path is absolute and the argument template is fixed. The model supplies only an app id and a workspace path or an `https` URL. The launched app is not sandboxed. It runs with normal Windows permissions. Approval is consent, not containment. The command path is separate, and it is not a Windows sandbox. The model has no git tool.

SP6 and SP7 are tests. They do not change accounts, firewall rules, or profile permissions on a user PC.
