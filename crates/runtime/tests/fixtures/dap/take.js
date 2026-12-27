function take(bucket, now) {
  let left = bucket.tokens;
  left = left - now;
  return left;
}

const bucket = { tokens: 3, "é": "日本", big: Array.from({ length: 250 }, (_, n) => n) };
let now = 0;
const every = setInterval(() => {
  console.log("left", take(bucket, now), process.argv.slice(2));
  now += 1;
  if (now === 3) clearInterval(every);
}, 20);
