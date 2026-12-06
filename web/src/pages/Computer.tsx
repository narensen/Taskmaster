import { AssistantWorkspace } from "../components/AssistantWorkspace";
import { navigate } from "../router";

export function Computer() {
  return (
    <AssistantWorkspace
      mode="computer"
      initialBotId="taskmaster-pa"
      onBackToBots={() => navigate("/bots")}
    />
  );
}
