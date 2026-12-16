import { forgetProjectSuggestions } from "./composer";
import { api } from "./api";
import { toast } from "./overlay";
import { setPrefs } from "./prefs";
import { queryClient } from "./query";
import { navigate } from "./router";

export function projectChanged(path: string) {
  setPrefs({ lastProject: path });
  forgetProjectSuggestions();
  window.dispatchEvent(new Event("taskmaster-project-changed"));
  void queryClient.invalidateQueries();
}

export function openProject(path: string, name: string) {
  void api
    .openProject(path)
    .then(() => {
      projectChanged(path);
      navigate("/runs");
      toast(`Opened ${name}`, path, 3000);
    })
    .catch((err) => toast("The project did not open", err instanceof Error ? err.message : String(err)));
}
