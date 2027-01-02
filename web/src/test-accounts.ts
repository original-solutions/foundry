import { fireEvent, screen, within } from "@testing-library/react";

export const openRowMenu = (row: HTMLElement) => fireEvent.keyDown(within(row).getByRole("button", { name: /^Actions for / }), { key: "Enter" });

export const menuWords = () => screen.queryAllByRole("menuitem").map((item) => item.textContent);

export const closeMenu = () => fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });

export function chooseAction(row: HTMLElement, action: string) {
  openRowMenu(row);
  fireEvent.click(screen.getByRole("menuitem", { name: action }));
}

export function offers(row: HTMLElement) {
  openRowMenu(row);
  const words = menuWords();
  closeMenu();
  return words;
}

export const problemLines = () => screen.queryAllByTestId("status-line").map((line) => line.textContent);

export const cellNames = (row: HTMLElement) => within(row).getAllByTestId("account-cell").map((cell) => cell.getAttribute("aria-label"));
