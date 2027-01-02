export const xtermMock = (activeLength: 0 | 1) => ({
  Terminal: class {
    cols = 80;
    rows = 24;
    options = {};
    loadAddon() {}
    open() {}
    focus() {}
    reset() {}
    resize() {}
    attachCustomKeyEventHandler() {}
    attachCustomWheelEventHandler() {}
    write() {}
    onData() {
      return { dispose() {} };
    }
    onResize() {
      return { dispose() {} };
    }
    onWriteParsed() {
      return { dispose() {} };
    }
    onScroll() {
      return { dispose() {} };
    }
    buffer = { active: { length: activeLength, viewportY: 0, baseY: 0, cursorY: 0, getLine: () => undefined } };
    registerLinkProvider() {
      return { dispose() {} };
    }
    registerMarker() {
      return { dispose() {} };
    }
    registerDecoration() {
      return { dispose() {} };
    }
    scrollToLine() {}
    dispose() {}
  },
});
