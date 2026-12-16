import { fireEvent, render, screen } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MAX_FILE } from "./api";
import { addFiles, AttachButton, FileChips, MOST_FILES, removeFile, sizeText } from "./Attachments";

const named = (name: string, size?: number) => {
  const file = new File(["x"], name, { type: name.endsWith(".png") ? "image/png" : "application/pdf" });
  if (size !== undefined) Object.defineProperty(file, "size", { value: size });
  return file;
};

afterEach(() => vi.unstubAllGlobals());

describe("addFiles", () => {
  it("keeps what is added after what was kept", () => {
    const a = named("a.png");
    const b = named("b.pdf");
    expect(addFiles([a], [b])).toEqual({ files: [a, b], refused: [] });
  });

  it("refuses a file over 25 MB by name and keeps the rest", () => {
    const ok = named("ok.png");
    const big = named("video.mov", MAX_FILE + 1);
    expect(addFiles([], [big, ok])).toEqual({ files: [ok], refused: ["video.mov is over 25 MB"] });
  });

  it("refuses two different files of one name over 25 MB with a single line", () => {
    const result = addFiles([], [named("video.mov", MAX_FILE + 1), named("video.mov", MAX_FILE + 2)]);
    expect(result.refused).toEqual(["video.mov is over 25 MB"]);
  });

  it("takes a file of exactly 25 MB", () => {
    const edge = named("edge.bin", MAX_FILE);
    expect(addFiles([], [edge]).files).toEqual([edge]);
  });

  it("keeps ten and refuses every further one with a single line", () => {
    const kept = Array.from({ length: MOST_FILES - 1 }, (_, i) => named(`k${i}.png`));
    const result = addFiles(kept, [named("a.png"), named("b.png"), named("c.png")]);
    expect(result.files).toHaveLength(10);
    expect(result.refused).toEqual(["At most 10 files. Left out b.png, c.png."]);
  });
});

describe("removeFile", () => {
  it("drops the file and the line about files left out, since there is room again, and keeps a line about a file too big", () => {
    const a = named("a.png");
    const b = named("b.png");
    expect(removeFile([a, b], ["video.mov is over 25 MB", "At most 10 files. Left out c.png."], a)).toEqual({ files: [b], refused: ["video.mov is over 25 MB"] });
  });
});

describe("sizeText", () => {
  it("reads bytes, whole kilobytes, and megabytes to one decimal under 10 and whole above", () => {
    expect(sizeText(512)).toBe("512 B");
    expect(sizeText(340 * 1024)).toBe("340 KB");
    expect(sizeText(1.2 * 1024 * 1024)).toBe("1.2 MB");
    expect(sizeText(12.4 * 1024 * 1024)).toBe("12 MB");
  });
});

describe("AttachButton", () => {
  it("opens a multiple file input with no accept filter, hands the files over and lets the same file be picked again", () => {
    const onFiles = vi.fn();
    render(<AttachButton onFiles={onFiles} />);
    const input = screen.getByLabelText("Attach files") as HTMLInputElement;
    expect(input.type).toBe("file");
    expect(input.multiple).toBe(true);
    expect(input.hasAttribute("accept")).toBe(false);
    const file = named("a.png");
    fireEvent.change(input, { target: { files: [file] } });
    expect(onFiles).toHaveBeenCalledWith([file]);
    expect(input.value).toBe("");
  });
});

describe("FileChips", () => {
  it("shows each file's name and size with a remove button, a thumbnail for an image only, and releases the thumbnail's URL on removal and unmount", () => {
    const make = vi.fn(() => "blob:shot");
    const revoke = vi.fn();
    vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: make, revokeObjectURL: revoke }));
    const shot = named("shot.png", 340 * 1024);
    const doc = named("notes.pdf", 512);
    const onRemove = vi.fn();
    const { container, unmount } = render(<FileChips files={[shot, doc]} onRemove={onRemove} />);
    expect(screen.getByRole("list", { name: "Attached files" })).toBeTruthy();
    expect(screen.getByText("shot.png")).toBeTruthy();
    expect(screen.getByText("340 KB")).toBeTruthy();
    expect(screen.getByText("512 B")).toBeTruthy();
    expect(container.querySelectorAll("img")).toHaveLength(1);
    expect(make).toHaveBeenCalledWith(shot);
    fireEvent.click(screen.getByRole("button", { name: "Remove notes.pdf" }));
    expect(onRemove).toHaveBeenCalledWith(doc);
    unmount();
    expect(revoke).toHaveBeenCalledWith("blob:shot");
  });

  it("keeps a later chip's thumbnail when an earlier chip is removed", () => {
    let made = 0;
    const make = vi.fn(() => `blob:${++made}`);
    const revoke = vi.fn();
    vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: make, revokeObjectURL: revoke }));
    const first = named("first.png");
    const second = named("second.png");
    const { rerender } = render(<FileChips files={[first, second]} onRemove={() => {}} />);
    expect(make).toHaveBeenCalledTimes(2);
    rerender(<FileChips files={[second]} onRemove={() => {}} />);
    expect(revoke.mock.calls).toEqual([["blob:1"]]);
    expect(make).toHaveBeenCalledTimes(2);
  });

  function Box({ start }: { start: File[] }) {
    const [files, setFiles] = useState(start);
    const attach = useRef<HTMLInputElement>(null);
    return (
      <form>
        <AttachButton onFiles={() => {}} inputRef={attach} />
        {files.length > 0 && <FileChips files={files} after={attach} onRemove={(gone) => setFiles(files.filter((f) => f !== gone))} />}
      </form>
    );
  }
  const remove = (name: string) => {
    const button = screen.getByRole("button", { name: `Remove ${name}` });
    button.focus();
    fireEvent.click(button);
  };

  it("puts the keyboard on the element its owner names when the last chip goes, whatever that element is called", () => {
    function Owned() {
      const [files, setFiles] = useState([named("a.pdf")]);
      const after = useRef<HTMLButtonElement>(null);
      return (
        <div>
          <button type="button" ref={after}>
            Add
          </button>
          {files.length > 0 && <FileChips files={files} after={after} onRemove={(gone) => setFiles(files.filter((f) => f !== gone))} />}
        </div>
      );
    }
    render(<Owned />);
    remove("a.pdf");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Add" }));
  });

  it("hands its file input to the ref its owner passes", () => {
    const input = { current: null as HTMLInputElement | null };
    render(<AttachButton onFiles={() => {}} inputRef={input} />);
    expect(input.current).toBe(screen.getByLabelText("Attach files"));
  });

  it("puts the keyboard on the next chip's remove button, then the one before, then Attach files, as chips go", () => {
    render(<Box start={[named("a.pdf"), named("b.pdf"), named("c.pdf")]} />);
    remove("b.pdf");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Remove c.pdf" }));
    remove("c.pdf");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Remove a.pdf" }));
    remove("a.pdf");
    expect(screen.queryByRole("list", { name: "Attached files" })).toBeNull();
    expect(document.activeElement).toBe(screen.getByLabelText("Attach files"));
  });
});
