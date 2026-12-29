import React from "react";
import {
  A11yPanel,
  A11yRange,
  BubblePanel,
  Counter,
  EffectPanel,
  FocusPanel,
  HoverPanel,
  InputPanel,
  KeyPanel,
  KeyedList,
  MeasurePanel,
  PersistentPanel,
  PortalPanel,
  ReactListPanel,
  StopPanel,
  SuspensePanel,
  Title,
} from "./components.jsx";

export const titleElement = <Title />;
export const counterElement = <Counter />;
export const listElement = <KeyedList />;
export const effectElement = <EffectPanel />;
export const bubbleElement = <BubblePanel />;
export const stopElement = <StopPanel />;
export const hoverElement = <HoverPanel />;
export const keyElement = <KeyPanel />;
export const focusElement = <FocusPanel />;
export const inputElement = <InputPanel />;
export const a11yElement = <A11yPanel />;
export const a11yRangeElement = <A11yRange />;
export const suspenseElement = <SuspensePanel />;
export const measureElement = <MeasurePanel />;
export const portalElement = <PortalPanel />;
export const reactListElement = <ReactListPanel />;
export const persistentElement = <PersistentPanel />;

export const classNameElement = <div id="bad-class" className="x" />;
export const unknownEventElement = <div id="bad-event" onFoo={() => {}} />;
export const unknownAriaElement = <div id="bad-aria" aria-wat={true} />;
export const nonFunctionEventElement = <div id="bad-handler" onClick={42} />;
export const disabledDivElement = <div id="bad-disabled" disabled={true} />;
