import Constants from "expo-constants";

const appVariant = Constants.expoConfig?.extra?.appVariant;

export const T3_CODE_BRAND_MARK_SOURCE =
  appVariant === "development"
    ? require("../../../../assets/dev/romulus-dev-ios-1024.png")
    : appVariant === "preview"
      ? require("../../../../assets/nightly/romulus-nightly-ios-1024.png")
      : require("../../../../assets/prod/romulus-ios-1024.png");
