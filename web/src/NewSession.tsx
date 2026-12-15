import { useMutation } from "@tanstack/react-query";
import { useRef, useState, type ReactElement } from "react";
import { Dialog } from "radix-ui";
import { AttachButton, addFiles, FileChips, removeFile } from "./Attachments";
import { couldNot } from "./labels";
import { FileNotSent, sendThenStart } from "./launch";
import { FirstPrompt, promptOf } from "./FirstPrompt";
import { button, field, Modal, primaryButton } from "./Modal";

export function NewSession({
  workspace,
  name,
  trigger = "New session",
  onClose,
  onStarted,
}: {
  workspace: string;
  name: string;
  trigger?: ReactElement | string;
  onClose?: () => void;
  onStarted?: (session: string) => void;
}) {
  const [open, setOpen] = useState(!!onClose);
  const [prompt, setPrompt] = useState("");
  const [files, setFiles] = useState<File[]>([]);
  const [refusals, setRefusals] = useState<string[]>([]);
  const sending = useRef<AbortController>(null);
  const start = useMutation({
    mutationFn: (input: { model: string; prompt?: string; files: File[]; signal: AbortSignal }) => sendThenStart(workspace, input.model, input.prompt, input.files, input.signal),
  });
  const change = (next: boolean) => {
    sending.current?.abort();
    setOpen(next);
    if (next) {
      setPrompt("");
      setFiles([]);
      setRefusals([]);
    } else onClose?.();
    start.reset();
  };
  const attach = (added: File[]) => {
    if (added.length === 0) return;
    const next = addFiles(files, added);
    setRefusals(next.refused);
    setFiles(next.files);
  };

  return (
    <Modal open={open} onOpenChange={change} trigger={onClose ? undefined : trigger} title={`New session in ${name}`} description="Starts Claude Code in the workspace, on your first prompt if you write one.">
      <form
        className="mt-3 space-y-3"
        onSubmit={(event) => {
          event.preventDefault();
          if (start.isPending) return;
          const model = String(new FormData(event.currentTarget).get("model"));
          sending.current = new AbortController();
          start.mutate({ model, prompt: promptOf(prompt), files, signal: sending.current.signal }, {
              onSuccess: (session) => {
                onStarted?.(session);
                change(false);
              },
            });
        }}
      >
        <label className="block">
          Model
          <input name="model" className={field} defaultValue="opus" required />
        </label>
        <div>
          <FirstPrompt id={`first-prompt-${workspace}`} value={prompt} onChange={setPrompt} autoFocus onFiles={start.isPending ? undefined : attach} />
          <div className="-ml-2 flex items-start">
            <AttachButton onFiles={attach} disabled={start.isPending} />
            {files.length > 0 && (
              <div className="min-w-0 flex-1 py-2">
                <FileChips
                  files={files}
                  disabled={start.isPending}
                  onRemove={(gone) => {
                    const next = removeFile(files, refusals, gone);
                    setFiles(next.files);
                    setRefusals(next.refused);
                  }}
                />
              </div>
            )}
          </div>
          {refusals.map((refusal) => (
            <p key={refusal} role="alert" className="text-xs text-red-400">
              {refusal}
            </p>
          ))}
        </div>
        {start.isError && (
          <p role="alert" className="text-red-400">
            {start.error instanceof FileNotSent ? `${start.error.message}. The session did not start.` : couldNot(`start a session in ${name}`, start.error)}
          </p>
        )}
        <div className="flex justify-end gap-2">
          <Dialog.Close className={button}>Cancel</Dialog.Close>
          <button type="submit" className={primaryButton} disabled={start.isPending}>
            Start
          </button>
        </div>
      </form>
    </Modal>
  );
}
