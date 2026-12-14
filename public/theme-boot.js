// Тема — до первой отрисовки. Основной код загружается модулем и позже.
(function () {
  try {
    var theme = window.localStorage.getItem("golos.theme");
    if (theme === "light" || theme === "dark") {
      document.documentElement.setAttribute("data-theme", theme);
    }
  } catch (error) {
    // Хранилище недоступно — остаётся системная тема.
  }
})();
