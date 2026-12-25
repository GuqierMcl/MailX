import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  StyleSheet,
  View,
  type LayoutChangeEvent,
  type StyleProp,
  type ViewStyle,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import Animated, {
  Easing,
  runOnJS,
  useAnimatedStyle,
  useReducedMotion,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";

const CHEVRON_DURATION_MS = 170;
const OPEN_DURATION_MS = 180;
const CLOSE_DURATION_MS = 155;
const SETTLE_TIMEOUT_MS = 260;

export function AnimatedChevron({
  open,
  size = 14,
  color,
  variant = "right-down",
}: {
  open: boolean;
  size?: number;
  color: string;
  /**
   * - "right-down" (default): `chevron-forward` rotating 0° -> 90° (tree/disclosure rows)
   * - "down-up": `chevron-down` rotating 0° -> 180° (expandable header cards)
   */
  variant?: "right-down" | "down-up";
}) {
  const reducedMotion = useReducedMotion();
  const progress = useSharedValue(open ? 1 : 0);

  useEffect(() => {
    const target = open ? 1 : 0;
    if (reducedMotion) {
      progress.value = target;
      return;
    }
    progress.value = withTiming(target, {
      duration: CHEVRON_DURATION_MS,
      easing: Easing.out(Easing.cubic),
    });
  }, [open, progress, reducedMotion]);

  const maxDeg = variant === "down-up" ? 180 : 90;

  const animatedStyle = useAnimatedStyle(() => ({
    transform: [{ rotate: `${progress.value * maxDeg}deg` }],
  }));

  return (
    <Animated.View style={[styles.chevronWrap, animatedStyle]}>
      <Ionicons
        name={variant === "down-up" ? "chevron-down" : "chevron-forward"}
        size={size}
        color={color}
      />
    </Animated.View>
  );
}

type CollapsiblePhase =
  | "closed"
  | "measuring"
  | "opening"
  | "open"
  | "closing";

/**
 * Lightweight 60fps UI-thread collapsible container:
 * - Renders naturally (`height: auto`) when settled open so nested sub-trees
 *   grow/shrink without clipping.
 * - During expand/collapse, animates height + opacity + subtle -4px glide on
 *   the UI thread, and reverses cleanly on rapid double-taps.
 */
export function AnimatedCollapsible({
  open,
  children,
  style,
}: {
  open: boolean;
  children: React.ReactNode;
  style?: StyleProp<ViewStyle>;
}) {
  const reducedMotion = useReducedMotion();
  const [phase, setPhase] = useState<CollapsiblePhase>(
    open ? "open" : "closed",
  );
  const phaseRef = useRef<CollapsiblePhase>(phase);
  phaseRef.current = phase;

  const measuredHeightRef = useRef(0);
  const seqRef = useRef(0);

  const animHeight = useSharedValue(0);
  const animOpacity = useSharedValue(open ? 1 : 0);
  const animTranslateY = useSharedValue(open ? 0 : -4);

  const finishOpen = useCallback((seq: number) => {
    if (seqRef.current !== seq) return;
    phaseRef.current = "open";
    setPhase("open");
  }, []);

  const finishClose = useCallback((seq: number) => {
    if (seqRef.current !== seq) return;
    phaseRef.current = "closed";
    setPhase("closed");
  }, []);

  const startOpenTo = useCallback(
    (targetHeight: number, duration: number) => {
      const seq = seqRef.current + 1;
      seqRef.current = seq;
      if (targetHeight <= 0) {
        phaseRef.current = "open";
        setPhase("open");
        return;
      }
      phaseRef.current = "opening";
      setPhase("opening");
      animOpacity.value = withTiming(1, {
        duration,
        easing: Easing.out(Easing.cubic),
      });
      animTranslateY.value = withTiming(0, {
        duration,
        easing: Easing.out(Easing.cubic),
      });
      animHeight.value = withTiming(
        targetHeight,
        {
          duration,
          easing: Easing.out(Easing.cubic),
        },
        (finished) => {
          if (finished) {
            runOnJS(finishOpen)(seq);
          }
        },
      );
    },
    [animHeight, animOpacity, animTranslateY, finishOpen],
  );

  useEffect(() => {
    if (reducedMotion) {
      seqRef.current += 1;
      const settled: CollapsiblePhase = open ? "open" : "closed";
      phaseRef.current = settled;
      setPhase(settled);
      return;
    }

    const curr = phaseRef.current;
    if (open) {
      if (curr === "open" || curr === "opening" || curr === "measuring") {
        return;
      }
      if (curr === "closing" && measuredHeightRef.current > 0) {
        startOpenTo(measuredHeightRef.current, OPEN_DURATION_MS);
        return;
      }
      // Fresh open from "closed": measure unconstrained content height first
      seqRef.current += 1;
      animHeight.value = 0;
      animOpacity.value = 0;
      animTranslateY.value = -4;
      phaseRef.current = "measuring";
      setPhase("measuring");
    } else {
      if (curr === "closed" || curr === "closing") return;
      if (curr === "measuring") {
        seqRef.current += 1;
        phaseRef.current = "closed";
        setPhase("closed");
        return;
      }
      const startHeight = measuredHeightRef.current;
      if (curr === "open") {
        if (startHeight <= 0) {
          seqRef.current += 1;
          phaseRef.current = "closed";
          setPhase("closed");
          return;
        }
        animHeight.value = startHeight;
        animOpacity.value = 1;
        animTranslateY.value = 0;
      }
      const seq = seqRef.current + 1;
      seqRef.current = seq;
      phaseRef.current = "closing";
      setPhase("closing");
      animOpacity.value = withTiming(0, {
        duration: CLOSE_DURATION_MS,
        easing: Easing.inOut(Easing.cubic),
      });
      animTranslateY.value = withTiming(-4, {
        duration: CLOSE_DURATION_MS,
        easing: Easing.inOut(Easing.cubic),
      });
      animHeight.value = withTiming(
        0,
        {
          duration: CLOSE_DURATION_MS,
          easing: Easing.inOut(Easing.cubic),
        },
        (finished) => {
          if (finished) {
            runOnJS(finishClose)(seq);
          }
        },
      );
    }
  }, [
    animHeight,
    animOpacity,
    animTranslateY,
    finishClose,
    open,
    reducedMotion,
    startOpenTo,
  ]);

  // Safety fallback so transient phases always settle even if interrupted
  useEffect(() => {
    if (phase === "open" || phase === "closed") return;
    const timer = setTimeout(() => {
      const settled: CollapsiblePhase = open ? "open" : "closed";
      if (phaseRef.current !== settled) {
        phaseRef.current = settled;
        setPhase(settled);
      }
    }, SETTLE_TIMEOUT_MS);
    return () => clearTimeout(timer);
  }, [phase, open]);

  const handleContentLayout = useCallback(
    (event: LayoutChangeEvent) => {
      const height = event.nativeEvent.layout.height;
      if (height > 0) {
        measuredHeightRef.current = height;
      }
      if (phaseRef.current === "measuring") {
        startOpenTo(height, OPEN_DURATION_MS);
      }
    },
    [startOpenTo],
  );

  const outerAnimatedStyle = useAnimatedStyle(() => ({
    height: animHeight.value,
  }));

  const innerAnimatedStyle = useAnimatedStyle(() => ({
    opacity: animOpacity.value,
    transform: [{ translateY: animTranslateY.value }],
  }));

  if (reducedMotion) {
    return open ? <View style={style}>{children}</View> : null;
  }

  if (phase === "closed") {
    return null;
  }

  if (phase === "open") {
    return (
      <View style={style} onLayout={handleContentLayout}>
        {children}
      </View>
    );
  }

  return (
    <Animated.View style={[styles.clipBox, outerAnimatedStyle]}>
      <Animated.View
        onLayout={handleContentLayout}
        style={[styles.absoluteInner, innerAnimatedStyle, style]}
      >
        {children}
      </Animated.View>
    </Animated.View>
  );
}

const styles = StyleSheet.create({
  chevronWrap: {
    alignItems: "center",
    justifyContent: "center",
  },
  clipBox: {
    overflow: "hidden",
  },
  absoluteInner: {
    position: "absolute",
    top: 0,
    left: 0,
    right: 0,
  },
});
