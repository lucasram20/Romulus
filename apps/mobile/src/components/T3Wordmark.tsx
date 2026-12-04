import type { ColorValue } from "react-native";
import Svg, { Path } from "react-native-svg";
import { withUniwind } from "uniwind";

const ThemedPath = withUniwind(Path);

/** Minimalist geometric silhouette of the Romulus twin-scroll column spirit mark. */
export function T3Wordmark(props: {
  readonly height: number;
  readonly color?: ColorValue;
  readonly colorClassName?: string;
}) {
  return (
    <Svg
      // oxlint-disable-next-line t3code/no-untranslated-copy -- brand name
      accessibilityLabel="Romulus"
      height={props.height}
      width={props.height}
      viewBox="0 0 100 100"
    >
      <ThemedPath
        fillRule="evenodd"
        clipRule="evenodd"
        d="M28 16C17.5 16 10 23.5 10 33.5C10 42.2 16 49 23.8 50.4L20.8 68.5C11.2 70.5 3 78.2 0 88.5V100H78.5C80.5 91.5 81 79.5 79 65L76.6 50.5C84.2 49 90 42.2 90 33.5C90 23.5 82.5 16 72 16H28ZM39 54C35.7 54 33 56.7 33 60C33 63.3 35.7 66 39 66C42.3 66 45 63.3 45 60C45 56.7 42.3 54 39 54ZM61 54C57.7 54 55 56.7 55 60C55 63.3 57.7 66 61 66C64.3 66 67 63.3 67 60C67 56.7 64.3 54 61 54Z"
        color={props.color}
        colorClassName={props.colorClassName}
        fill="currentColor"
      />
    </Svg>
  );
}
