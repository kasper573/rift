// The landing page's gallery: a grid of videos, each opening into a player that steps through
// them with previous and next, and closes back to the grid. The open video is named in the
// page's address, so the browser's back goes back to the grid and a link opens it again.
const gallery = document.querySelector(".gallery");
const grid = gallery.querySelector(".gallery-grid");
const tiles = [...gallery.querySelectorAll(".gallery-tile")];
const player = gallery.querySelector(".gallery-player");
const picture = player.querySelector(".player-picture");
const title = player.querySelector(".player-title");
const count = player.querySelector(".player-count");
const calm = matchMedia("(prefers-reduced-motion: reduce)");
const SHARED = "gallery-picture";
// Where a tile's picture rests while it isn't previewed, in seconds: a few in, past any fade.
const PREVIEW_AT = 6;
let open = -1;

// The page changes inside a view transition where the browser has them, so a tile's picture
// grows into the player and back again; elsewhere it changes at once.
function transition(change, step = "") {
  document.documentElement.dataset.galleryStep = step;
  if (!document.startViewTransition || calm.matches) {
    change();
    return Promise.resolve();
  }
  return document.startViewTransition(change).finished;
}

function tilePicture(index) {
  return tiles[index].querySelector(".tile-picture");
}

function show(index) {
  const tile = tiles[index];
  open = index;
  picture.src = tile.dataset.src;
  title.textContent = tile.dataset.title;
  count.textContent = `${index + 1} / ${tiles.length}`;
}

function play() {
  picture.play().catch(() => {});
}

function enter(index) {
  tilePicture(index).style.viewTransitionName = SHARED;
  transition(() => {
    tilePicture(index).style.viewTransitionName = "";
    picture.style.viewTransitionName = SHARED;
    show(index);
    grid.hidden = true;
    player.hidden = false;
    gallery.dataset.view = "player";
  }).then(() => {
    picture.focus({ preventScroll: true });
    play();
  });
}

function leave() {
  const index = open;
  picture.pause();
  open = -1;
  transition(() => {
    picture.style.viewTransitionName = "";
    tilePicture(index).style.viewTransitionName = SHARED;
    player.hidden = true;
    grid.hidden = false;
    gallery.dataset.view = "grid";
    picture.removeAttribute("src");
    picture.load();
  }).then(() => {
    tilePicture(index).style.viewTransitionName = "";
    tiles[index].focus({ preventScroll: true });
  });
  tiles[index].scrollIntoView({ block: "nearest" });
}

function step(by) {
  const index = (open + by + tiles.length) % tiles.length;
  picture.pause();
  transition(() => show(index), by > 0 ? "next" : "previous").then(play);
  history.replaceState({ gallery: index }, "", `#${tiles[index].dataset.slug}`);
}

// Back to the grid the way the video was opened: through the browser's history when opening it
// added a page there.
function back() {
  if (history.state?.gallery !== undefined) {
    history.back();
  } else {
    history.replaceState(null, "", location.pathname + location.search);
    leave();
  }
}

tiles.forEach((tile, index) => {
  const preview = tilePicture(index);
  preview.addEventListener("loadedmetadata", () => {
    preview.currentTime = Math.min(PREVIEW_AT, preview.duration / 2);
  }, { once: true });
  tile.addEventListener("click", () => {
    history.pushState({ gallery: index }, "", `#${tile.dataset.slug}`);
    enter(index);
  });
  tile.addEventListener("pointerenter", () => {
    preview.currentTime = 0;
    preview.play().catch(() => {});
  });
  tile.addEventListener("pointerleave", () => {
    preview.pause();
    preview.currentTime = PREVIEW_AT;
  });
});

player.querySelector(".player-back").addEventListener("click", back);
player.querySelector(".player-previous").addEventListener("click", () => step(-1));
player.querySelector(".player-next").addEventListener("click", () => step(1));

document.addEventListener("keydown", (event) => {
  if (open < 0 || event.defaultPrevented) {
    return;
  }
  if (event.key === "Escape") {
    back();
  } else if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
    // The player's own controls seek with the arrows while it has the keyboard.
    if (event.target === picture && !event.altKey) {
      return;
    }
    step(event.key === "ArrowRight" ? 1 : -1);
  }
});

// The video the page's address names, if it names one.
function named() {
  const index = tiles.findIndex((tile) => `#${tile.dataset.slug}` === location.hash);
  return index < 0 ? undefined : index;
}

// Moving through the history, or a link to a video on the page already open.
window.addEventListener("popstate", (event) => {
  const index = event.state?.gallery ?? named();
  if (index === undefined) {
    if (open >= 0) {
      leave();
    }
  } else if (open < 0) {
    enter(index);
  } else if (index !== open) {
    show(index);
  }
});

const linked = named();
if (linked !== undefined) {
  // The grid goes under the linked video in the history, so going back shows it.
  history.replaceState(null, "", location.pathname + location.search);
  history.pushState({ gallery: linked }, "", `#${tiles[linked].dataset.slug}`);
  enter(linked);
}
