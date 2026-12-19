//! Static TypeScript runtime preamble and manifest schema documentation.

pub(super) const RUNTIME_PREAMBLE_DTS: &str = r#"// Auto-generated from the installed `gary` binary. Do not commit into plugin folders.

declare function require(specifier: string): any;

declare function setTimeout(cb: () => void, ms?: number): number;
declare function clearTimeout(id: number): void;
declare function setInterval(cb: () => void, ms?: number): number;
declare function clearInterval(id: number): void;

declare namespace task {
  function spawn<T>(fn: () => T | Promise<T>): any;
  function defer(fn: () => void): any;
  function delay(seconds: number, fn: () => void): any;
  function wait(seconds: number): Promise<void>;
  function cancel(handle: any): void;
}

declare namespace JSX {
  type Element = any;
  type Child = Element | string | number | boolean | null | undefined | Child[];

  interface BaseProps {
    key?: string;
    children?: Child;
    w?: number | string;
    h?: number | string;
    minW?: number;
    minH?: number;
    maxW?: number;
    maxH?: number;
    grow?: number | boolean;
    shrink?: number | boolean;
    pad?: number;
    px?: number;
    py?: number;
    pt?: number;
    pr?: number;
    pb?: number;
    pl?: number;
    m?: number;
    mx?: number;
    my?: number;
    mt?: number;
    mr?: number;
    mb?: number;
    ml?: number;
    gap?: number;
    align?: string;
    justify?: string;
    center?: boolean;
    wrap?: boolean;
    opacity?: number;
    fill?: string | number;
    hover?: string | number;
    press?: string | number;
    border?: string | number;
    borderWidth?: number;
    outline?: string | number;
    outlineWidth?: number;
    radius?: number;
    corners?: [number, number, number, number];
    clip?: boolean | string | number;
    scrollY?: boolean;
    scrollX?: boolean;
    stickBottom?: boolean;
    role?: string;
    label?: string;
    help?: string;
    selected?: boolean;
    focusable?: boolean;
    disabled?: boolean;
    cursor?: string;
    color?: string | number;
    size?: number;
    weight?: string | number;
    lineHeight?: number;
    tracking?: number;
    mono?: boolean;
    tabular?: boolean;
    noWrap?: boolean;
    truncate?: boolean;
    selectable?: boolean;
    textAlign?: string;
    maxLines?: number;
    fadeOut?: boolean;
    onPress?: () => void;
    onHover?: (hovered: boolean) => void;
    onMiddlePress?: () => void;
    onDrag?: (ev: any) => void;
    onScroll?: (ev: any) => void;
    [prop: string]: any;
  }

  interface SfSymbolProps extends BaseProps {
    name: string;
    size?: number;
    color?: string;
  }

  interface MaterialProps extends BaseProps {
    kind?: "glass" | "sidebar" | "popover" | "blur" | "backdrop";
    radius?: number;
  }

  interface DividerProps extends BaseProps {
    vertical?: boolean;
    thickness?: number;
  }

  interface IntrinsicElements {
    row: BaseProps;
    col: BaseProps;
    box: BaseProps;
    spacer: BaseProps;
    text: BaseProps;
    rich: BaseProps;
    virtualList: BaseProps & {
      count: number;
      estimatedRowHeight: number;
      renderRow: (index: number) => Element;
      version?: number;
      rowKey?: (index: number) => string;
    };
    "sf-symbol": SfSymbolProps;
    material: MaterialProps;
    divider: DividerProps;
  }
}

declare module "@rune/ui" {
  export function row(props?: JSX.BaseProps, children?: JSX.Child): JSX.Element;
  export function col(props?: JSX.BaseProps, children?: JSX.Child): JSX.Element;
  export function box(props?: JSX.BaseProps, children?: JSX.Child): JSX.Element;
  export function spacer(props?: JSX.BaseProps): JSX.Element;
  export function text(propsOrText?: JSX.BaseProps | string, children?: JSX.Child): JSX.Element;
  export function rich(props?: JSX.BaseProps, children?: JSX.Child): JSX.Element;
  export function virtualList(props: JSX.IntrinsicElements["virtualList"]): JSX.Element;
  export function hex(value: string): number;
  export const [key: string]: any;
}
"#;

pub(super) const MANIFEST_DOC: &str = r#"# manifest.json (schemaVersion: 2)

Required fields:
  schemaVersion : 2
  id            : "<namespace>.<name>" (lowercase ASCII, digits, hyphens; "gary." reserved)
  kinds         : non-empty array of "bar-widget" | "bar" | "panel" | "overlay" | "menu" | "service"
  entryPoints   : { [kind]: "<relative .ts|.tsx|.js|.jsx path>" }

Optional fields:
  name            : display name string
  uses            : string[] or { [kind]: string[] } — capability host modules (@gary/<cap>)
  subscribes      : string[] or { [kind]: string[] } — StateHub topics
  surfaces        : { [panel|overlay|menu]: string[] } — named surfaces (export function <name>(view))
  hotkeys         : { [id]: "cmd+shift+k" } — global accelerators (delivered to export function onHotkey)
  mediakeys       : ("volume-up" | "volume-down" | "mute" | "brightness-up" | "brightness-down" | "play" | "next" | "previous" | "illumination-up" | "illumination-down")[]
  keepLoaded      : ("panel" | "overlay" | "menu")[]
  settings        : { [key]: any }

Plugin exports:
  export function render(view)          // primary view (bar-widget, bar, or surface "main")
  export function <surfaceName>(view)   // named surface listed in manifest.surfaces
  export function saveHotState()        // optional state preserved across hot reloads
  export function loadHotState(state)   // optional state restored after hot reload
  export function onHotkey(hotkey)      // global hotkey callback
  export function <anyMethod>(...args)  // callable via `gary call <plugin> <anyMethod> ...`
"#;
