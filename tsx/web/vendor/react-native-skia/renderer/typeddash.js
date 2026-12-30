export const mapKeys = obj => {
  "worklet";

  return Object.keys(obj);
};
export const exhaustiveCheck = a => {
  "worklet";

  throw new Error(`Unexhaustive handling for ${a}`);
};

// Shallow eq on props (without children)
export const shallowEq = (p1, p2) => {
  let count1 = 0;
  for (const key in p1) {
    if (key === "children") {
      continue;
    }
    if (!(key in p2) || p1[key] !== p2[key]) {
      return false;
    }
    count1++;
  }
  let count2 = 0;
  for (const key in p2) {
    if (key !== "children") {
      count2++;
    }
  }
  return count1 === count2;
};
//# sourceMappingURL=typeddash.js.map