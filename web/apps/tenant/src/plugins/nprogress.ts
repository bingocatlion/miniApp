import NProgress from 'nprogress';

/** Setup plugin NProgress */
export function setupNProgress() {
  NProgress.configure({
    easing: 'ease',
    speed: 500,
    barSelector: '.bar',
    spinnerSelector: '.spinner',
    template: '<div class="bar" aria-hidden="true"><div class="peg"></div></div>' +
      '<div class="spinner" aria-hidden="true"><div class="spinner-icon"></div></div>'
  });

  // mount on window
  window.NProgress = NProgress;
}
